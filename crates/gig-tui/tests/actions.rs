// TUI-SPEC sections 5 and 10: real gig-core in a temp home, driven by key
// events through the app's own routing, so no terminal is involved.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gig_core::clock;
use gig_core::config::{Config, Paths, Tui};
use gig_core::db;
use gig_core::models::{DraftStatus, OrderStatus, ProjectType};
use gig_core::repo::orders as repo_orders;
use gig_core::services::{orders, Ctx};
use gig_tui::actions::{self, Action, Effect};
use gig_tui::app::{App, Needs, Outcome, View};
use gig_tui::data::Calendar;
use gig_tui::dialog::Dialog;
use gig_tui::dock::{Focus, InputMode, ResultKind};
use gig_tui::form::Form;
use gig_tui::theme::{Appearance, ColorMode, Theme};
use gig_tui::themes::Catalog;
use std::path::Path;
use tempfile::TempDir;

// Minimal templates: the skill's real ones live outside this crate.
fn test_ctx(root: &Path) -> Ctx {
    let paths = Paths::under_root(root);
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.general.dev_root = root.join("dev");
    config.general.archive_root = root.join("archive");
    config.general.drafts_dir = std::path::PathBuf::new();
    config.general.templates_dir = root.join("templates");
    std::fs::create_dir_all(&config.general.dev_root).unwrap();
    let t = &config.general.templates_dir;
    std::fs::create_dir_all(t).unwrap();
    for (name, text) in [
        ("NOTES.md.j2", "# {{ slug }}\n\nmaterial: {{ material_path }}\n"),
        (
            "JOB.md.j2",
            "# {{ title }}\n\n- slug: {{ slug }}\n{% if client_words %}\n## Client words\n\n{{ client_words }}\n{% endif %}{% if draft_notes %}\n## Draft notes\n\n{{ draft_notes }}\n{% endif %}",
        ),
        ("QUOTE.md.j2", "# Quote\n\n- price: {{ currency }} {{ price }}\n"),
        ("AGENTS.md.j2", "# Agents\n\nRead .gig/JOB.md first.\n"),
        ("README.md.j2", "# {{ title }}\n"),
        ("gitignore", ".venv/\ndelivery/\n"),
    ] {
        std::fs::write(t.join(name), text).unwrap();
    }
    let conn = db::open(&paths.db_file).unwrap();
    Ctx {
        paths,
        config,
        conn,
    }
}

struct Harness {
    _dir: TempDir,
    app: App,
    // What the event loop would do next on the terminal, the clipboard or
    // an uploader, for assertions.
    left: Vec<Needs>,
}

impl Harness {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(dir.path());
        let catalog = Catalog::load(&ctx.paths.themes_dir());
        let mut app = App::new(
            ctx,
            &Tui::default(),
            Theme::DARK,
            catalog,
            ColorMode::TrueColor,
            Appearance::Dark,
            Calendar::Local,
        );
        app.refresh();
        Self {
            _dir: dir,
            app,
            left: Vec::new(),
        }
    }

    fn key(&mut self, code: KeyCode) {
        self.route(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(&mut self, c: char) {
        self.route(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn route(&mut self, key: KeyEvent) {
        let outcome = self.app.ui.handle_key(key);
        self.left.extend(self.app.settle(outcome));
    }

    fn chars(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    fn backspaces(&mut self, n: usize) {
        for _ in 0..n {
            self.key(KeyCode::Backspace);
        }
    }

    fn order(&self, slug: &str) -> gig_core::models::Order {
        repo_orders::resolve(&self.app.ctx.conn, slug).unwrap()
    }

    fn register(&mut self, slug: &str, price: Option<i64>) -> i64 {
        let created = orders::new(
            &self.app.ctx,
            &orders::NewOrderInput {
                slug,
                title: "Title",
                price_minor: price,
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool],
                material_path: None,
                platform: None,
                external_id: None,
                client_words: None,
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: true,
            },
        )
        .unwrap();
        self.app.refresh();
        created.order.id
    }

    fn deliver(&mut self, id: i64) {
        repo_orders::set_text(&self.app.ctx.conn, id, "started_at", Some(&clock::now())).unwrap();
        repo_orders::set_text(&self.app.ctx.conn, id, "delivered_at", Some(&clock::now())).unwrap();
        repo_orders::set_status(&self.app.ctx.conn, id, OrderStatus::Delivered).unwrap();
        self.app.refresh();
    }

    fn paid(&mut self, slug: &str) {
        orders::paid(&self.app.ctx, Some(slug), None, None, None, None).unwrap();
        self.app.refresh();
    }

    // A write succeeded: a green result line says so (no write is silent)
    // and nothing waits to be closed.
    fn done(&mut self, says: &str) {
        let r = self.app.ui.result.clone().expect("a result line");
        assert_eq!(r.kind, ResultKind::Done, "{}", r.text);
        assert!(r.text.contains(says), "{says:?} in {:?}", r.text);
        assert_eq!(self.app.ui.dialog, None);
        assert_eq!(self.app.ui.form, None);
        self.app.ui.result = None;
    }

    // Nothing open and nothing said: a No, a Keep it, an Esc.
    fn closed_quietly(&self) {
        assert_eq!(self.app.ui.dialog, None);
        assert_eq!(self.app.ui.form, None);
        assert_eq!(self.app.ui.result, None);
    }

    fn dialog(&self) -> &Dialog {
        self.app.ui.dialog.as_ref().unwrap_or_else(|| {
            panic!(
                "a dialog, got form {:?} result {:?}",
                self.app.ui.form, self.app.ui.result
            )
        })
    }

    fn options(&self) -> Vec<String> {
        self.dialog()
            .choices
            .iter()
            .map(|c| c.label.clone())
            .collect()
    }

    // The dialog as read: title, target, facts, question.
    fn dialog_text(&self) -> String {
        let d = self.dialog();
        let mut out = vec![d.title.clone()];
        if let Some((slug, title)) = &d.target {
            out.push(format!("{slug}  {title}"));
        }
        out.extend(d.facts.iter().map(|f| f.text()));
        out.push(d.question.clone());
        out.join("\n")
    }

    fn form(&self) -> &Form {
        self.app.ui.form.as_ref().unwrap_or_else(|| {
            panic!(
                "a form, got result {:?} and dialog {:?}",
                self.app.ui.result, self.app.ui.dialog
            )
        })
    }

    // The message under field `label`.
    fn error_under(&self, label: &str) -> Option<String> {
        self.form().field(label).unwrap().error.clone()
    }

    // The result line of a refusal or a warning, taken.
    fn result(&mut self, kind: ResultKind) -> String {
        let r = self.app.ui.result.take().expect("a result line");
        assert_eq!(r.kind, kind, "{}", r.text);
        r.full_text()
    }

    // After `/new`: the result line, then the new order's Detail with the
    // files it got.
    fn created(&mut self, slug: &str) -> (String, Vec<String>) {
        let r = self.app.ui.result.take().expect("a result line");
        // gig-core's warnings (a defaulted cut ratio) turn it amber; they
        // are also listed in the Detail.
        let c = self.app.ui.created.clone().expect("the files it got");
        let kind = if c.warnings.is_empty() {
            ResultKind::Done
        } else {
            ResultKind::Warning
        };
        assert_eq!(r.kind, kind, "{}", r.text);
        assert!(self.app.ui.detail_open, "the new order's Detail");
        assert_eq!(self.app.ui.view, View::Orders);
        let shown = self.app.ui.subject().order().map(|r| r.order.slug.clone());
        assert_eq!(shown.as_deref(), Some(slug));
        assert_eq!(c.slug, slug);
        (r.text, c.files)
    }
}

// ---- /paid: 1 Yes, 2 Change the amount or date, 3 No ----

#[test]
fn paid_yes_records_the_recorded_price_paid_today() {
    let mut h = Harness::new();
    let id = h.register("tk-paid", Some(80_000));
    h.deliver(id);
    h.app.ui.selected = Some(id);
    h.key(KeyCode::Char('p'));
    let today = clock::today();
    assert_eq!(h.dialog().title, "Record payment");
    let text = h.dialog_text();
    assert!(text.contains("tk-paid  Title"), "{text}");
    assert!(
        text.contains(&format!(
            "800 CNY  paid today, {today} \u{b7} take-home 480"
        )),
        "{text}"
    );
    assert_eq!(h.options(), ["Yes", "Change the amount or date", "No"]);
    h.key(KeyCode::Char('1'));
    h.done("tk-paid is paid");
    let o = h.order("tk-paid");
    assert_eq!(o.status, OrderStatus::Paid);
    assert_eq!(o.paid_at.as_deref(), Some(today.as_str()));
    let until = clock::date_plus_days(&today, h.app.ctx.config.general.warranty_days).unwrap();
    assert_eq!(o.warranty_until.as_deref(), Some(until.as_str()));
    assert_eq!(o.price_minor, Some(80_000));
    // The snapshot refreshed after the call.
    assert_eq!(
        h.app.ui.data.order(id).unwrap().order.status,
        OrderStatus::Paid
    );
}

#[test]
fn paid_option_2_opens_the_form_for_another_amount_or_date() {
    let mut h = Harness::new();
    let id = h.register("tk-amount", Some(80_000));
    h.deliver(id);
    h.key(KeyCode::Char('p'));
    h.key(KeyCode::Char('2'));
    assert_eq!(h.app.ui.dialog, None);
    assert_eq!(h.form().get("date"), clock::today());
    assert_eq!(h.form().get("amount"), "800.00");
    h.backspaces(10);
    h.chars("2026-09-01");
    h.key(KeyCode::Tab);
    h.backspaces(6);
    h.chars("750.5");
    h.key(KeyCode::Enter);
    h.done("tk-amount is paid");
    let o = h.order("tk-amount");
    assert_eq!(o.status, OrderStatus::Paid);
    assert_eq!(o.paid_at.as_deref(), Some("2026-09-01"));
    assert_eq!(o.price_minor, Some(75_050));
}

#[test]
fn paid_no_and_esc_record_nothing() {
    let mut h = Harness::new();
    let id = h.register("tk-nopay", Some(1000));
    h.deliver(id);
    for no in [KeyCode::Char('3'), KeyCode::Esc] {
        h.key(KeyCode::Char('p'));
        h.key(no);
        h.closed_quietly();
        assert_eq!(h.order("tk-nopay").status, OrderStatus::Delivered, "{no:?}");
    }
    // Arrows move the choice; Enter confirms it.
    h.key(KeyCode::Char('p'));
    h.key(KeyCode::Down);
    h.key(KeyCode::Down);
    h.key(KeyCode::Enter);
    h.closed_quietly();
    assert_eq!(h.order("tk-nopay").status, OrderStatus::Delivered);
    // A price-less order says so; Yes still records the payment.
    let bare = h.register("tk-bare", None);
    h.deliver(bare);
    h.app.ui.selected = Some(bare);
    h.key(KeyCode::Char('p'));
    assert!(
        h.dialog_text().contains("no price recorded"),
        "{}",
        h.dialog_text()
    );
    h.key(KeyCode::Enter);
    h.done("tk-bare is paid");
}

#[test]
fn refusals_are_shown_verbatim_and_change_nothing() {
    let mut h = Harness::new();
    let id = h.register("tk-stale", Some(1000));
    h.deliver(id);
    h.key(KeyCode::Char('p'));
    // The CLI records the payment while the dialog is open: gig-core
    // refuses the second one, code first, and nothing is left open.
    orders::paid(&h.app.ctx, Some("tk-stale"), None, None, None, None).unwrap();
    h.key(KeyCode::Char('1'));
    let text = h.result(ResultKind::Refused);
    assert_eq!(
        text,
        "invalid_state: invalid state: order is already paid; pass --received or --warranty-start"
    );
    assert_eq!(h.app.ui.dialog, None);
    // A command that does not apply says why in amber and opens nothing.
    h.key(KeyCode::Char('p'));
    assert_eq!(
        h.result(ResultKind::Warning),
        "/paid needs a delivered order"
    );
    assert_eq!(h.app.ui.dialog, None);
}

// ---- /start: 1 Start, 2 No ----

#[test]
fn start_dialog_options() {
    let mut h = Harness::new();
    h.register("tk-start", Some(1000));
    h.key(KeyCode::Char('s'));
    assert_eq!(h.dialog().title, "Start work");
    assert!(
        h.dialog_text()
            .contains("10 CNY  queued 0d \u{b7} moves to in progress"),
        "{}",
        h.dialog_text()
    );
    assert_eq!(h.options(), ["Start", "No"]);
    for no in [KeyCode::Char('2'), KeyCode::Esc] {
        h.key(no);
        h.closed_quietly();
        assert_eq!(h.order("tk-start").status, OrderStatus::Queued, "{no:?}");
        h.key(KeyCode::Char('s'));
    }
    h.key(KeyCode::Char('1'));
    h.done("started tk-start: now in_progress");
    assert_eq!(h.order("tk-start").status, OrderStatus::InProgress);
    // In progress, `s` does not apply.
    h.key(KeyCode::Char('s'));
    assert_eq!(
        h.result(ResultKind::Warning),
        "/start needs a queued or delivered order"
    );
    // A delivered order starts a revision, as `gig start` does.
    let id = h.order("tk-start").id;
    h.deliver(id);
    h.key(KeyCode::Char('s'));
    assert_eq!(h.dialog().title, "Start a revision");
    h.key(KeyCode::Enter);
    h.done("now in_progress");
    let o = h.order("tk-start");
    assert_eq!(o.status, OrderStatus::InProgress);
    assert!(o.notes.contains("revision started"), "{}", o.notes);
}

// ---- /cancel: reason form, then 1 Cancel the order, 2 Keep it ----

#[test]
fn cancel_asks_in_a_numbered_dialog_that_starts_on_keep_it() {
    let mut h = Harness::new();
    h.register("tk-cancel", None);

    // Kept: Esc, the default under Enter, and 2.
    for keep in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('2')] {
        h.key(KeyCode::Char('x'));
        h.chars("client left");
        h.key(KeyCode::Enter);
        let d = h.dialog();
        assert!(d.danger);
        assert_eq!(d.chosen, 1, "Keep it is chosen first");
        assert_eq!(h.options(), ["Cancel the order", "Keep it"]);
        assert!(h.dialog_text().contains("client left"));
        h.key(keep);
        h.closed_quietly();
        let o = h.order("tk-cancel");
        assert_eq!(o.status, OrderStatus::Queued, "{keep:?}");
        assert_eq!(o.cancel_reason, None);
    }

    h.key(KeyCode::Char('x'));
    h.chars("client left");
    h.key(KeyCode::Enter);
    h.key(KeyCode::Char('1'));
    h.done("tk-cancel is cancelled");
    let o = h.order("tk-cancel");
    assert_eq!(o.status, OrderStatus::Cancelled);
    assert_eq!(o.cancel_reason.as_deref(), Some("client left"));
}

#[test]
fn cancel_needs_a_reason_before_it_asks() {
    let mut h = Harness::new();
    h.register("tk-empty", None);
    h.key(KeyCode::Char('x'));
    h.key(KeyCode::Enter);
    assert_eq!(
        h.app.ui.dialog, None,
        "no dialog offers a cancel sure to fail"
    );
    refused_under(&mut h, "reason", "reason is empty");
    assert_eq!(h.order("tk-empty").status, OrderStatus::Queued);
}

// A cancelled order leaves Orders for History. The refresh after the call
// moves the selection to the row below it rather than back to the top,
// and closes a Detail the order was shown in.
#[test]
fn slash_cancel_moves_the_selection_to_the_next_row() {
    let mut h = Harness::new();
    for slug in ["tk-one", "tk-two", "tk-three", "tk-four"] {
        h.register(slug, None);
    }
    let listed =
        |h: &Harness| -> Vec<i64> { h.app.ui.order_list().iter().map(|r| r.order.id).collect() };
    let before = listed(&h);
    let cancel = |h: &mut Harness| {
        h.chars("/cancel");
        h.key(KeyCode::Enter);
        h.chars("client left");
        h.key(KeyCode::Enter);
        assert_eq!(h.options(), ["Cancel the order", "Keep it"]);
        h.key(KeyCode::Char('1'));
        h.done("is cancelled");
    };
    h.app.ui.selected = Some(before[1]);
    cancel(&mut h);
    assert_eq!(listed(&h), [before[0], before[2], before[3]]);
    assert_eq!(h.app.ui.selected, Some(before[2]), "the next row");
    // From its Detail: back to the list, on the row below.
    h.key(KeyCode::Enter);
    assert!(h.app.ui.detail_open);
    cancel(&mut h);
    assert!(!h.app.ui.detail_open);
    assert_eq!(listed(&h), [before[0], before[3]]);
    assert_eq!(h.app.ui.selected, Some(before[3]));
    let history: Vec<i64> = h.app.ui.data.history().iter().map(|r| r.order.id).collect();
    assert!(history.contains(&before[1]) && history.contains(&before[2]));
    assert!(h.left.is_empty(), "{:?}", h.left);
}

// ---- the discard dialog: 1 Discard, 2 Keep editing ----

#[test]
fn esc_on_a_changed_form_asks_before_dropping_it() {
    let mut h = Harness::new();
    h.register("tk-typed", None);
    // Untouched: Esc closes at once.
    h.key(KeyCode::Char('x'));
    h.key(KeyCode::Esc);
    h.closed_quietly();
    // Typed into: Esc asks; Keep editing brings it back as typed.
    h.key(KeyCode::Char('x'));
    h.chars("client left");
    h.key(KeyCode::Esc);
    assert_eq!(h.dialog().title, "Discard changes");
    assert_eq!(h.options(), ["Discard", "Keep editing"]);
    assert!(h.dialog_text().contains("Cancel order \u{b7} tk-typed"));
    h.key(KeyCode::Char('2'));
    assert_eq!(h.form().get("reason"), "client left");
    // Esc in the dialog is its last option: Keep editing.
    h.key(KeyCode::Esc);
    h.key(KeyCode::Esc);
    assert_eq!(h.form().get("reason"), "client left");
    h.chars("!");
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('1'));
    h.closed_quietly();
    assert_eq!(h.order("tk-typed").status, OrderStatus::Queued);
    // Typed and deleted again counts as untouched.
    h.key(KeyCode::Char('x'));
    h.chars("ab");
    h.backspaces(2);
    h.key(KeyCode::Esc);
    h.closed_quietly();
}

// ---- the command menu, through gig-core ----

#[test]
fn the_menu_runs_the_highlighted_command() {
    let mut h = Harness::new();
    let id = h.register("tk-menu", Some(1000));
    h.deliver(id);
    // `/pa` highlights /paid; Enter opens its dialog.
    h.chars("/pa");
    assert_eq!(h.app.ui.focus, Focus::Input(InputMode::Command));
    h.key(KeyCode::Enter);
    assert_eq!(h.dialog().title, "Record payment");
    h.key(KeyCode::Char('1'));
    h.done("tk-menu is paid");
    // Tab completes the name; Down moves the highlight first.
    h.chars("/s");
    h.key(KeyCode::Down);
    h.key(KeyCode::Tab);
    let completed = h.app.ui.command.clone();
    assert!(
        completed.starts_with('/') && completed.len() > 2,
        "{completed}"
    );
    // A command that does not apply is still listed and says why.
    h.key(KeyCode::Esc);
    h.chars("/start");
    let items = h.app.ui.menu_items();
    assert_eq!(items[0].cmd.name, "start");
    assert_eq!(items[0].applies, Err("needs a queued or delivered order"));
    h.key(KeyCode::Enter);
    assert_eq!(
        h.result(ResultKind::Warning),
        "/start needs a queued or delivered order"
    );
    assert_eq!(h.app.ui.focus, Focus::List);
    assert_eq!(h.app.ui.dialog, None);
    // Nothing matches: refused, as an unknown name.
    h.chars("/zzz");
    h.key(KeyCode::Enter);
    assert!(h
        .result(ResultKind::Refused)
        .starts_with("unknown command /zzz"));
}

// ---- forms ----

// The order a second `register` would refuse, in gig-core's own words.
fn taken_by_gig_core(h: &Harness, slug: &str) -> String {
    let e = orders::new(
        &h.app.ctx,
        &orders::NewOrderInput {
            slug,
            title: "Title",
            price_minor: None,
            currency: None,
            cut_ratio: None,
            project_types: &[ProjectType::Tool],
            material_path: None,
            platform: None,
            external_id: None,
            client_words: None,
            from_draft: false,
            adopt: false,
            adopt_status: None,
            no_scaffold: true,
        },
    )
    .unwrap_err();
    actions::field_message(&e)
}

#[test]
fn a_taken_slug_is_refused_in_the_form() {
    let mut h = Harness::new();
    h.register("tk-taken", Some(1000));
    h.key(KeyCode::Char('N'));
    h.chars("tk-taken");
    h.key(KeyCode::Tab);
    h.chars("Title");
    h.ctrl('s');
    // No call: the form stays, the field says why in gig-core's words, the
    // activity line too, and the focus is back on the slug.
    let says = taken_by_gig_core(&h, "tk-taken");
    assert_eq!(says, "order slug tk-taken already exists");
    assert_eq!(h.error_under("slug"), Some(says.clone()));
    assert_eq!(h.form().focus, 0);
    assert!(h.result(ResultKind::Refused).contains(&says));
    // Typing clears the error; a bad slug is caught with gig-core's words.
    h.key(KeyCode::Backspace);
    assert_eq!(h.error_under("slug"), None);
    h.chars("X Y");
    h.ctrl('s');
    let e = h.error_under("slug").unwrap();
    assert!(e.starts_with("invalid slug \"tk-takeX Y\""), "{e}");
    assert_eq!(h.app.ui.data.orders.len(), 1, "nothing written");
}

#[test]
fn leaving_the_slug_field_checks_it() {
    let mut h = Harness::new();
    h.register("tk-taken", Some(1000));
    h.key(KeyCode::Char('N'));
    let slug_error = |h: &Harness| h.form().field("slug").unwrap().error.clone();
    // Tabbing past an empty slug says nothing yet.
    h.key(KeyCode::Tab);
    assert_eq!(slug_error(&h), None);
    h.key(KeyCode::BackTab);
    h.chars("Bad Slug");
    assert_eq!(slug_error(&h), None, "not while typing");
    h.key(KeyCode::Tab);
    assert!(
        slug_error(&h).is_some_and(|e| e.starts_with("invalid slug \"Bad Slug\"")),
        "{:?}",
        slug_error(&h)
    );
    h.key(KeyCode::BackTab);
    h.backspaces(8);
    h.chars("tk-taken");
    h.key(KeyCode::Down);
    assert_eq!(
        slug_error(&h).as_deref(),
        Some("order slug tk-taken already exists")
    );
    h.key(KeyCode::Up);
    h.chars("-2");
    h.key(KeyCode::Tab);
    assert_eq!(slug_error(&h), None);
}

// A quote draft's slug is checked on leaving it as gig-core's drafts::new
// checks it: not an order's, not another draft's. The snapshot stands in
// for the database.
#[test]
fn leaving_the_draft_slug_checks_it_against_orders_and_drafts() {
    let mut h = Harness::new();
    h.register("tk-order", None);
    drafts_new(&h.app.ctx, "tk-old");
    gig_core::services::drafts::drop(&h.app.ctx, "tk-old", "no budget", true).unwrap();
    h.app.refresh();
    let core = |h: &Harness, slug: &str| {
        let e = gig_core::services::drafts::new(&h.app.ctx, slug, None, None, None).unwrap_err();
        actions::field_message(&e)
    };
    h.key(KeyCode::Char('D'));
    h.chars("tk-order");
    h.key(KeyCode::Tab);
    let says = core(&h, "tk-order");
    assert_eq!(says, "an order named tk-order already exists");
    assert_eq!(h.error_under("slug"), Some(says));
    h.key(KeyCode::BackTab);
    h.backspaces(8);
    h.chars("tk-old");
    h.key(KeyCode::Tab);
    let says = core(&h, "tk-old");
    assert_eq!(says, "draft slug tk-old already exists");
    assert_eq!(h.error_under("slug"), Some(says));
    assert_eq!(h.app.ui.data.drafts.len(), 1, "nothing written");
}

// Leaving a field runs gig-core's own rule on it, so the form says what
// the call would say, before any call.
#[test]
fn leaving_a_field_refuses_it_in_gig_cores_words() {
    let mut h = Harness::new();
    let id = h.register("tk-rules", Some(1000));
    h.deliver(id);
    h.paid("tk-rules");
    h.key(KeyCode::Char('k'));
    h.backspaces(1);
    h.chars("-1");
    h.key(KeyCode::Tab);
    let core = orders::scorecard(
        &h.app.ctx,
        Some("tk-rules"),
        &orders::ScorecardInput {
            decisions: -1,
            repeat_questions: 0,
            cleanups: 0,
            report_reworks: 0,
            score: 3,
            note: None,
        },
    )
    .unwrap_err();
    assert_eq!(
        h.error_under("decisions"),
        Some(actions::field_message(&core))
    );
    assert_eq!(h.app.ui.data.order(id).unwrap().scorecard, None);
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('1'));
    // The price form: a price below zero, and the reason it needs.
    h.key(KeyCode::Char('$'));
    h.backspaces(10);
    h.chars("-5");
    h.key(KeyCode::Tab);
    let core = orders::price(&h.app.ctx, Some("tk-rules"), -500, "x").unwrap_err();
    assert_eq!(h.error_under("amount"), Some(actions::field_message(&core)));
    h.key(KeyCode::BackTab);
    h.backspaces(2);
    h.chars("5");
    h.ctrl('s');
    let core = orders::price(&h.app.ctx, Some("tk-rules"), 500, " ").unwrap_err();
    assert_eq!(h.error_under("reason"), Some(actions::field_message(&core)));
    assert_eq!(h.order("tk-rules").price_minor, Some(1000));
}

#[test]
fn new_order_scaffolds_like_the_cli() {
    let mut h = Harness::new();
    h.key(KeyCode::Char('N'));
    h.chars("tk-new");
    h.key(KeyCode::Tab);
    h.chars("图像去噪工具");
    h.key(KeyCode::Tab);
    h.chars("1200");
    h.key(KeyCode::Tab);
    h.key(KeyCode::Right); // custom -> tool (wraps)
    h.key(KeyCode::Tab);
    h.chars("/mnt/virtiofs/42");
    h.key(KeyCode::Tab);
    h.chars("xianyu");
    // Enter moves on from a single-line field; in the multi-line client
    // words it breaks the line, typed in place.
    h.key(KeyCode::Enter);
    h.chars("please");
    h.key(KeyCode::Enter);
    h.chars("denoise");
    h.key(KeyCode::Tab);
    // Enter on the last field submits.
    h.key(KeyCode::Enter);

    let (text, files) = h.created("tk-new");
    let o = h.order("tk-new");
    assert_eq!(o.status, OrderStatus::Queued);
    assert_eq!(o.title, "图像去噪工具");
    assert_eq!(o.price_minor, Some(120_000));
    assert_eq!(o.project_type, ProjectType::Tool);
    assert_eq!(o.material_path.as_deref(), Some("/mnt/virtiofs/42"));
    assert_eq!(o.platform.as_deref(), Some("xianyu"));
    assert_eq!(o.client_words.as_deref(), Some("please\ndenoise"));
    let dev = h.app.ctx.config.general.dev_root.join("tk-new");
    for f in [
        ".gig/JOB.md",
        ".gig/QUOTE.md",
        "AGENTS.md",
        "README.md",
        ".gitignore",
    ] {
        assert!(dev.join(f).is_file(), "{f}");
        assert!(files.iter().any(|x| x == f), "{f} in {files:?}");
    }
    let job = std::fs::read_to_string(dev.join(".gig/JOB.md")).unwrap();
    assert!(job.contains("please\ndenoise"), "{job}");
    assert!(
        text.starts_with("registered tk-new \u{b7} next step: grill \u{b7} created "),
        "{text}"
    );
    assert!(text.contains(".gig/JOB.md"), "{text}");
    // Esc goes back to the list with the new order selected.
    h.key(KeyCode::Esc);
    assert!(!h.app.ui.detail_open && h.app.ui.created.is_none());
    assert_eq!(h.app.ui.selected, Some(o.id));
}

#[test]
fn drafts_new_and_promote() {
    let mut h = Harness::new();
    h.register("tk-order", Some(1000));
    // `D` registers a quote draft from Orders; it joins the list as the
    // last group.
    h.key(KeyCode::Char('D'));
    h.chars("tk-draft");
    h.key(KeyCode::Tab);
    h.chars("Draft title");
    h.key(KeyCode::Tab);
    h.chars("/mnt/m");
    h.key(KeyCode::Tab);
    h.key(KeyCode::Right); // none -> tool
    h.key(KeyCode::Enter);
    h.done("created draft tk-draft");
    assert_eq!(h.app.ui.view, View::Orders);
    let slugs: Vec<&str> = h.app.ui.entries().iter().map(|e| e.slug()).collect();
    assert_eq!(slugs, ["tk-order", "tk-draft"]);
    // The last NOTES.md line is read for the expansion.
    let d = h.app.ui.data.open_drafts().next().unwrap().clone();
    let notes = Path::new(&d.notes_dir).join("NOTES.md");
    let body: String = (1..=50).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&notes, format!("{body}\n\n")).unwrap();
    h.app.refresh();
    assert_eq!(
        h.app.ui.data.last_notes_line.get(&d.id).map(String::as_str),
        Some("line 50")
    );

    // Down onto the draft; Enter opens its Detail, which shows NOTES.md,
    // read only.
    h.key(KeyCode::Down);
    assert_eq!(h.app.ui.selected_draft().map(|x| x.id), Some(d.id));
    h.key(KeyCode::Enter);
    assert!(h.app.ui.detail_open);
    assert_eq!(h.app.ui.subject().draft().map(|x| x.id), Some(d.id));
    let text = h.app.ui.data.draft_notes.get(&d.id).cloned().unwrap();
    assert!(text.starts_with(&body), "the whole file");
    h.key(KeyCode::Esc);
    assert!(!h.app.ui.detail_open);
    assert!(std::fs::read_to_string(&notes).unwrap().starts_with(&body));

    // Order keys do not apply to a draft and say so.
    h.key(KeyCode::Char('p'));
    assert_eq!(h.result(ResultKind::Warning), "/paid needs an order");
    h.key(KeyCode::Char('P'));
    let f = h.form();
    assert_eq!(f.get("slug"), "tk-draft");
    assert!(f.field("slug").unwrap().locked);
    assert!(f.field("from draft").unwrap().is_on());
    assert_eq!(f.get("title"), "Draft title");
    assert_eq!(f.get("type"), "tool");
    assert_eq!(f.get("material"), "/mnt/m");
    // The locked slug cannot be typed into: focus starts on the title.
    h.chars("!");
    h.ctrl('s');
    let (text, _) = h.created("tk-draft");
    assert!(text.contains("next step: grill"), "{text}");
    let o = h.order("tk-draft");
    assert_eq!(o.title, "Draft title!");
    assert_eq!(o.material_path.as_deref(), Some("/mnt/m"));
    let d = h
        .app
        .ui
        .data
        .drafts
        .iter()
        .find(|d| d.slug == "tk-draft")
        .unwrap();
    assert_eq!(d.status, DraftStatus::Promoted);
    assert_eq!(d.promoted_order_id, Some(o.id));
}

// ---- /archive: the report, then 1 OK ----

#[test]
fn archive_preview_reports_in_a_dialog_and_moves_nothing() {
    let mut h = Harness::new();
    let id = h.register("tk-arch", Some(1000));
    h.deliver(id);
    h.paid("tk-arch");
    h.key(KeyCode::Char('A'));
    assert_eq!(h.dialog().title, "Archive preview");
    let text = h.dialog_text();
    assert!(text.contains("blocked: warranty runs until"), "{text}");
    assert!(text.contains("blocked: no scorecard"), "{text}");
    assert!(text.contains("dirty: none"), "{text}");
    assert!(text.contains("Have the agent archive"), "{text}");
    assert_eq!(h.options(), ["OK"]);
    h.key(KeyCode::Esc);
    h.closed_quietly();
    assert_eq!(h.order("tk-arch").status, OrderStatus::Paid);
    // A queued order is not one to archive.
    h.register("tk-queued", None);
    h.app.ui.selected = Some(h.order("tk-queued").id);
    h.key(KeyCode::Char('A'));
    assert_eq!(
        h.result(ResultKind::Warning),
        "/archive needs a paid or cancelled order"
    );
}

#[test]
fn other_forms_reach_gig_core() {
    let mut h = Harness::new();
    let id = h.register("tk-misc", Some(10_000));
    h.key(KeyCode::Char('s'));
    h.key(KeyCode::Char('1'));
    h.done("started tk-misc");

    h.key(KeyCode::Char('$'));
    h.backspaces(10);
    h.chars("150");
    h.key(KeyCode::Tab);
    h.chars("scope grew");
    h.key(KeyCode::Enter);
    h.done("tk-misc price is now 150");
    assert_eq!(h.order("tk-misc").price_minor, Some(15_000));

    // The description is typed in place; Ctrl+E hands it to $EDITOR,
    // whose text comes back into the field.
    h.key(KeyCode::Char('c'));
    h.chars("add a");
    h.ctrl('e');
    let Some(Needs::EditField(i)) = h.left.pop() else {
        panic!("editor effect expected")
    };
    assert_eq!(actions::field_text(&h.app.ui, i), "add a");
    actions::set_edited_field(&mut h.app.ui, i, "add a CLI\nand a GUI");
    h.key(KeyCode::Tab);
    h.backspaces(1);
    h.chars("20");
    h.key(KeyCode::Enter);
    h.done("recorded a requirement change for tk-misc");
    assert_eq!(h.order("tk-misc").price_minor, Some(17_000));
    let changes = &h.app.ui.data.order(id).unwrap().requirement_changes;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].description, "add a CLI\nand a GUI");

    // A note of three lines, typed in place; Ctrl+S submits it.
    h.key(KeyCode::Char('n'));
    assert_eq!(h.form().title, "Add a note \u{b7} tk-misc");
    h.chars("called the client");
    h.key(KeyCode::Enter);
    h.chars("they want a CLI");
    h.key(KeyCode::Enter);
    h.chars("and a GUI later");
    h.ctrl('s');
    h.done("added a note to tk-misc");
    assert!(h
        .order("tk-misc")
        .notes
        .contains("called the client\nthey want a CLI\nand a GUI later"));

    // `e` needs a JOB.md, so the editor never creates one ...
    h.key(KeyCode::Char('e'));
    assert!(h.left.is_empty());
    assert_eq!(h.app.ui.dialog, None);
    assert_eq!(h.result(ResultKind::Warning), "/edit needs .gig/JOB.md");
    // ... and opens `<dev_path>/.gig/JOB.md` when it is there.
    let dev = h.order("tk-misc").dev_path.unwrap();
    let job = Path::new(&dev).join(".gig").join("JOB.md");
    std::fs::create_dir_all(job.parent().unwrap()).unwrap();
    std::fs::write(&job, "# x\n").unwrap();
    h.key(KeyCode::Char('e'));
    assert_eq!(h.left.pop(), Some(Needs::EditFile(job)));
    h.key(KeyCode::Char('y'));
    assert_eq!(
        h.result(ResultKind::Warning),
        "/copy needs a link; the order has none"
    );

    // The scorecard is for paid orders.
    h.key(KeyCode::Char('k'));
    assert_eq!(h.result(ResultKind::Warning), "/score needs a paid order");
    h.deliver(id);
    h.paid("tk-misc");
    h.key(KeyCode::Char('k'));
    h.chars("2");
    for _ in 0..4 {
        h.key(KeyCode::Tab);
    }
    h.key(KeyCode::Right); // 3 -> 4
    h.key(KeyCode::Enter); // on to the note, the last field
    h.chars("smooth");
    h.key(KeyCode::Enter);
    h.done("saved the scorecard of tk-misc");
    let sc = h.app.ui.data.order(id).unwrap().scorecard.clone().unwrap();
    assert_eq!(sc.decisions, Some(2));
    assert_eq!(sc.score, Some(4));
    assert_eq!(sc.note.as_deref(), Some("smooth"));
}

// ---- uploads and sends: the package dialog, then the uploader or channel ----

use gig_core::delivery::{uploader_by_name, UploadOpts, UploadResult, Uploader};
use gig_core::models::{Channel, PackageKind, PackageStatus};
use gig_core::services::packages;
use gig_tui::app::Clip;
use gig_tui::clipboard::Copied;
use gig_tui::upload::{UploadJob, UploadKind, Uploaded};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Waits until the drawing side has seen the last report, so the test is
// not timing bound.
struct FakeUploader {
    seen_done: Arc<AtomicBool>,
    keys: Mutex<Vec<String>>,
}

impl FakeUploader {
    fn new() -> Self {
        Self {
            seen_done: Arc::new(AtomicBool::new(false)),
            keys: Mutex::new(Vec::new()),
        }
    }
}

impl Uploader for FakeUploader {
    fn name(&self) -> &str {
        "s3:fake"
    }

    fn upload(&self, local: &Path, opts: &UploadOpts) -> gig_core::Result<UploadResult> {
        assert!(
            opts.progress.is_some(),
            "the TUI passes a progress callback"
        );
        self.keys
            .lock()
            .unwrap()
            .push(opts.object_key.clone().unwrap());
        for part in 1..=3 {
            opts.report(part * 10, 30);
            std::thread::sleep(Duration::from_millis(5));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.seen_done.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(UploadResult {
            url: format!(
                "https://s3.test/{}",
                local.file_name().unwrap().to_string_lossy()
            ),
            short_url: Some("https://go.test/abc".into()),
            expires_at: Some(1_900_000_000),
            provider: "s3:fake".into(),
            file_size: std::fs::metadata(local).unwrap().len(),
            pwd: None,
        })
    }
}

// Takes the worker's messages as the event loop does at each spinner
// frame, until the upload ends. Each progress the spinner row shows goes
// to `seen` as it shows, so a fake can be released by what the dashboard
// saw. Returns the link the loop would copy and the progress shown.
fn poll_to_end(h: &mut Harness, mut seen: impl FnMut(u64, u64)) -> (Option<Clip>, Vec<(u64, u64)>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut shown = Vec::new();
    loop {
        let clip = h.app.poll_upload();
        let Some(running) = &h.app.ui.upload else {
            return (clip, shown);
        };
        let now = (running.sent, running.total);
        if now.1 > 0 && shown.last() != Some(&now) {
            seen(now.0, now.1);
            shown.push(now);
        }
        assert!(Instant::now() < deadline, "the worker went quiet");
        std::thread::sleep(Duration::from_millis(1));
    }
}

// The link of a finished upload, which the loop hands to the clipboard;
// here the clipboard takes it.
fn copied(h: &mut Harness, clip: Option<Clip>) -> Uploaded {
    let Some(clip) = clip else {
        panic!("a link to copy, result {:?}", h.app.ui.result)
    };
    let Clip::Upload(_, done) = clip.clone() else {
        panic!("an upload's link, got {clip:?}")
    };
    h.app.copied(clip, Ok(Copied::Clipboard));
    *done
}

// A confirmed upload through the app, with a fake uploader that waits
// until the spinner row has shown its last report.
fn run_upload(h: &mut Harness, job: UploadJob) -> (Uploaded, Vec<(u64, u64)>) {
    let fake = FakeUploader::new();
    let seen_done = fake.seen_done.clone();
    h.app.start_upload(job, Box::new(fake));
    let (clip, shown) = poll_to_end(h, |sent, total| {
        if sent == total {
            seen_done.store(true, Ordering::SeqCst);
        }
    });
    (copied(h, clip), shown)
}

fn with_checked_package(h: &mut Harness, slug: &str, kind: PackageKind) -> (i64, String) {
    let id = h.register(slug, Some(50_000));
    orders::start(&h.app.ctx, Some(slug)).unwrap();
    let dev = PathBuf::from(h.order(slug).dev_path.unwrap());
    let pkg = format!("{slug}-v1");
    let dir = dev.join("delivery").join(&pkg);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manual.pdf"), "pdf bytes").unwrap();
    packages::build_package(&h.app.ctx, Some(slug), &pkg, kind, true, &[]).unwrap();
    h.app.refresh();
    h.app.ui.selected = Some(id);
    (id, pkg)
}

// `[delivery.baidupcs]` points at `bin`, so pan is offered whatever this
// machine's PATH holds.
fn with_uploaders(h: &mut Harness, bin: &Path) {
    let d = &mut h.app.ctx.config.delivery;
    d.uploader = "s3:a".into();
    for name in ["a", "b"] {
        d.s3.insert(
            name.into(),
            gig_core::config::S3 {
                bucket: "bucket".into(),
                region: "r".into(),
                endpoint: "https://s3.example.test".into(),
                ..Default::default()
            },
        );
    }
    d.folder.insert(
        "vm".into(),
        gig_core::config::Folder {
            path: h._dir.path().join("vm"),
        },
    );
    d.baidupcs.bin = bin.to_string_lossy().into_owned();
}

fn upload_job(h: &mut Harness) -> UploadJob {
    match h.left.pop() {
        Some(Needs::Upload(job)) => job,
        other => panic!("upload effect expected, got {other:?}"),
    }
}

#[test]
fn the_uploader_dialog_offers_the_default_then_every_other_uploader() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    let (_, pkg) = with_checked_package(&mut h, "tk-pick", PackageKind::Full);

    h.key(KeyCode::Char('u'));
    assert_eq!(h.dialog().title, "Upload a package");
    assert_eq!(
        h.options(),
        [format!("{pkg} \u{b7} full \u{b7} 1 file"), "No".into()]
    );
    h.key(KeyCode::Char('1'));
    assert_eq!(
        h.options(),
        [
            "Upload with s3:a",
            "Upload with baidupcs",
            "Upload with s3:b",
            "Copy into folder:vm",
            "No"
        ]
    );
    h.key(KeyCode::Char('3'));
    let job = upload_job(&mut h);
    assert_eq!(job.uploader, "s3:b");
    assert_eq!(
        job.kind,
        UploadKind::Package {
            slug: "tk-pick".into(),
            package_id: pkg,
        }
    );
    assert_eq!(h.app.ui.dialog, None);
    // No uploads nothing; neither does Esc in the package dialog.
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('1'));
    h.key(KeyCode::Char('5'));
    h.closed_quietly();
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Esc);
    h.closed_quietly();
    assert!(h.left.is_empty());

    // The artifact dialog offers the same uploaders.
    let file = h._dir.path().join("report.pdf");
    std::fs::write(&file, "report").unwrap();
    h.key(KeyCode::Char('U'));
    h.chars(&file.display().to_string());
    h.key(KeyCode::Enter);
    assert_eq!(h.dialog().title, "Upload an artifact");
    assert_eq!(h.options()[3], "Copy into folder:vm");
    h.key(KeyCode::Char('4'));
    let job = upload_job(&mut h);
    assert_eq!(job.uploader, "folder:vm");
    assert!(matches!(job.kind, UploadKind::Artifact { .. }));
}

#[test]
fn an_unset_default_offers_each_configured_uploader() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    h.app.ctx.config.delivery.uploader = String::new();
    with_checked_package(&mut h, "tk-none", PackageKind::Full);
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('1'));
    assert_eq!(
        h.options(),
        [
            "Upload with baidupcs",
            "Upload with s3:a",
            "Upload with s3:b",
            "Copy into folder:vm",
            "No"
        ]
    );
    assert!(h.left.is_empty());
}

// The chosen uploader is the one `App::upload` builds and runs: here a fake
// baidupcs-go, so the package goes out as a Pan Share, and the spinner row
// gets the bytes baidupcs-go reports while it uploads.
#[cfg(unix)]
#[test]
fn the_job_runs_with_the_chosen_uploader_and_shows_the_pwd() {
    use gig_core::delivery::baidupcs::fake::{self, FakeBaidupcs, Reply};
    let mut h = Harness::new();
    let fake = FakeBaidupcs::install(h._dir.path()).unwrap();
    with_uploaders(&mut h, &fake.bin());
    let (id, pkg) = with_checked_package(&mut h, "tk-pan", PackageKind::Full);
    let zip = gig_core::repo::packages::find(&h.app.ctx.conn, id, &pkg)
        .unwrap()
        .unwrap()
        .zip_path;
    let size = std::fs::metadata(&zip).unwrap().len();
    fake.reply("meta", Reply::meta(size)).unwrap();
    // The upload prints its progress, then waits for the gate before it
    // succeeds: the dashboard must see the progress while the upload runs.
    let gate = h._dir.path().join("progress-seen");
    fake.hold_upload(&gate).unwrap();

    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('1'));
    assert_eq!(h.options()[1], "Upload with baidupcs");
    h.key(KeyCode::Char('2'));
    let job = upload_job(&mut h);

    h.app.upload(job);
    let (clip, shown) = poll_to_end(&mut h, |_, _| {
        if !gate.exists() {
            std::fs::write(&gate, "").unwrap();
        }
    });
    let done = copied(&mut h, clip);

    // The fake's progress lines describe 50 MiB: those are the bytes the
    // spinner row showed before the upload finished.
    assert!(
        shown
            .iter()
            .any(|&(sent, total)| total == fake::SIZE && sent > 0),
        "{shown:?}"
    );
    assert!(
        fake.calls().iter().any(|c| c.starts_with("upload ")),
        "{:?}",
        fake.calls()
    );
    let link = format!("{}?pwd={}", fake::LINK, fake::PWD);
    assert_eq!(done.link.as_deref(), Some(link.as_str()));
    assert_eq!(done.pwd.as_deref(), Some(fake::PWD));
    // The result line names the extraction code and carries the link.
    let r = h.app.ui.result.clone().expect("the result line");
    assert_eq!(r.kind, ResultKind::Done);
    assert!(
        r.text
            .contains(&format!("copied \u{b7} code {}", fake::PWD)),
        "{}",
        r.text
    );
    assert_eq!(r.link.as_deref(), Some(link.as_str()));

    let row = h.app.ui.data.order(id).unwrap();
    let p = row.packages.iter().find(|p| p.package_id == pkg).unwrap();
    assert_eq!(p.channel, Some(Channel::Pan));
    assert_eq!(p.uploader.as_deref(), Some("baidupcs"));
    assert_eq!(p.short_url, None);
}

#[test]
fn upload_package_shows_progress_and_delivers() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    let (id, pkg) = with_checked_package(&mut h, "tk-up", PackageKind::Full);

    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('1'));
    let text = h.dialog_text();
    assert!(text.contains(&pkg), "{text}");
    assert!(text.contains("full \u{b7} "), "{text}");
    assert!(text.contains("the order becomes delivered"), "{text}");
    // Nothing changed before an uploader was chosen.
    assert_eq!(h.order("tk-up").status, OrderStatus::InProgress);
    h.key(KeyCode::Char('1'));
    let job = upload_job(&mut h);
    assert_eq!(job.uploader, "s3:a");

    let (done, shown) = run_upload(&mut h, job);
    assert!(shown.contains(&(30, 30)), "{shown:?}");
    assert!(
        shown.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress only grows: {shown:?}"
    );
    assert_eq!(done.link.as_deref(), Some("https://go.test/abc"));
    assert_eq!(done.order_status, Some(OrderStatus::Delivered));
    let r = h.app.ui.result.clone().expect("the result line");
    assert_eq!(
        r.text,
        "uploaded tk-up-v1 \u{b7} copied \u{b7} order delivered"
    );
    assert_eq!(r.link.as_deref(), Some("https://go.test/abc"));

    // The state transition went through gig-core.
    assert_eq!(h.order("tk-up").status, OrderStatus::Delivered);
    let row = h.app.ui.data.order(id).unwrap();
    let p = row.packages.iter().find(|p| p.package_id == pkg).unwrap();
    assert_eq!(p.status, PackageStatus::Sent);
    assert_eq!(p.channel, Some(Channel::Oss));
    assert_eq!(p.short_url.as_deref(), Some("https://go.test/abc"));
    assert_eq!(p.uploader.as_deref(), Some("s3:fake"));
    assert_eq!(
        actions::latest_link(row).as_deref(),
        Some("https://go.test/abc")
    );

    // Sent packages are no longer offered: an amber line, no dialog.
    h.key(KeyCode::Char('u'));
    assert_eq!(h.app.ui.dialog, None);
    assert_eq!(
        h.result(ResultKind::Warning),
        "/upload needs a checked package"
    );
}

#[test]
fn upload_refusals_are_shown_before_the_uploader_dialog() {
    let mut h = Harness::new();
    with_checked_package(&mut h, "tk-stale", PackageKind::Full);
    // The zip is rebuilt after the check: gig-core wants a new check.
    let dev = PathBuf::from(h.order("tk-stale").dev_path.unwrap());
    std::fs::write(dev.join("delivery/tk-stale-v1/manual.pdf"), "changed").unwrap();
    gig_core::package::build::build(&dev, "tk-stale-v1", PackageKind::Full, false, &[]).unwrap();
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('1'));
    let text = h.result(ResultKind::Refused);
    assert!(text.starts_with("needs_check: "), "{text}");
    assert!(text.contains("changed since it was checked"), "{text}");
    assert_eq!(h.app.ui.dialog, None);
    assert_eq!(h.order("tk-stale").status, OrderStatus::InProgress);
}

#[test]
fn no_uploader_configured_is_an_error_not_a_panic() {
    let mut h = Harness::new();
    // A fresh home: the default is unset.
    let job = UploadJob::new(
        UploadKind::Package {
            slug: "tk".into(),
            package_id: "tk-v1".into(),
        },
        &h.app.ctx.config.delivery.uploader,
    );
    let e = match uploader_by_name(&h.app.ctx.config, &h.app.ctx.paths, &job.uploader) {
        Ok(_) => panic!("a fresh home has no uploader"),
        Err(e) => e,
    };
    // A red line: the code, then gig-core's message verbatim.
    h.app.upload(job);
    assert_eq!(h.app.ui.upload, None);
    assert_eq!(h.result(ResultKind::Refused), format!("{}: {e}", e.code()));
}

// ---- /sent: package, then 1 Phone, 2 Other, 3 No, then the note ----

#[test]
fn sent_by_phone_with_a_note() {
    let mut h = Harness::new();
    let (_, pkg) = with_checked_package(&mut h, "tk-phone", PackageKind::Full);
    h.key(KeyCode::Char('m'));
    assert_eq!(h.dialog().title, "Mark a package sent");
    h.key(KeyCode::Char('1'));
    let text = h.dialog_text();
    assert!(text.contains("the order becomes delivered"), "{text}");
    assert_eq!(h.options(), ["Phone", "Other", "No"]);
    assert_eq!(h.order("tk-phone").status, OrderStatus::InProgress);
    h.key(KeyCode::Char('1'));
    assert_eq!(h.form().title, format!("Sent by phone \u{b7} {pkg}"));
    h.chars("via gsconnect");
    h.key(KeyCode::Enter);
    h.done("as sent via phone \u{b7} order delivered");
    let o = h.order("tk-phone");
    assert_eq!(o.status, OrderStatus::Delivered);
    assert!(
        o.notes
            .contains(&format!("sent {pkg} via phone: via gsconnect")),
        "{}",
        o.notes
    );
    let p = &h.app.ui.data.order(o.id).unwrap().packages[0];
    assert_eq!(p.channel, Some(Channel::Phone));
}

#[test]
fn sent_other_without_a_note_keeps_a_preview_order_in_progress() {
    let mut h = Harness::new();
    with_checked_package(&mut h, "tk-prev", PackageKind::Preview);
    h.key(KeyCode::Char('m'));
    h.key(KeyCode::Char('1'));
    assert!(h.dialog_text().contains("the order stays in progress"));
    h.key(KeyCode::Char('2'));
    h.key(KeyCode::Enter);
    h.done("as sent via other");
    let o = h.order("tk-prev");
    assert_eq!(o.status, OrderStatus::InProgress);
    assert!(!o.notes.contains("via other"), "an empty note writes none");
    let p = &h.app.ui.data.order(o.id).unwrap().packages[0];
    assert_eq!(p.channel, Some(Channel::Other));
    assert_eq!(p.status, PackageStatus::Sent);
}

#[test]
fn sent_no_and_esc_record_nothing() {
    let mut h = Harness::new();
    let (id, _) = with_checked_package(&mut h, "tk-unsent", PackageKind::Full);
    // No in the package dialog, No and Esc in the channel dialog, Esc on
    // the untouched note form.
    h.key(KeyCode::Char('m'));
    h.key(KeyCode::Char('2'));
    h.closed_quietly();
    for no in [KeyCode::Char('3'), KeyCode::Esc] {
        h.key(KeyCode::Char('m'));
        h.key(KeyCode::Char('1'));
        h.key(no);
        h.closed_quietly();
    }
    h.key(KeyCode::Char('m'));
    h.key(KeyCode::Char('1'));
    h.key(KeyCode::Char('2'));
    h.key(KeyCode::Esc);
    h.closed_quietly();
    assert_eq!(h.order("tk-unsent").status, OrderStatus::InProgress);
    let p = &h.app.ui.data.order(id).unwrap().packages[0];
    assert_eq!(p.status, PackageStatus::Checked);
}

#[test]
fn upload_artifact_from_a_typed_path() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    let id = h.register("tk-art", None);
    orders::start(&h.app.ctx, Some("tk-art")).unwrap();
    h.app.refresh();
    h.app.ui.selected = Some(id);
    let file = h._dir.path().join("report.pdf");
    std::fs::write(&file, "report").unwrap();

    h.key(KeyCode::Char('U'));
    h.form();
    h.chars(&file.display().to_string());
    h.key(KeyCode::Enter);
    let text = h.dialog_text();
    assert!(text.contains("report.pdf"), "{text}");
    assert!(
        text.contains("6 B \u{b7} the order status does not change"),
        "{text}"
    );
    // CONTEXT.md: an artifact never replaces the package gate, and
    // gig-core's warning says what delivers the order instead.
    let undelivered = "order stays in_progress: a delivery artifact does not deliver it; send a full client package (gig package build <package-id> --order tk-art --kind full --write-manifest, then gig package upload <package-id> --order tk-art)";
    assert!(text.contains(&format!("warning: {undelivered}")), "{text}");
    h.key(KeyCode::Char('1'));
    let job = upload_job(&mut h);
    assert_eq!(job.label(), "Uploading report.pdf");
    let (done, shown) = run_upload(&mut h, job);
    assert!(!shown.is_empty());
    assert_eq!(done.order_status, None);
    assert_eq!(done.link.as_deref(), Some("https://go.test/abc"));
    // The warning takes the place a package's new status has, in amber.
    let r = h.app.ui.result.clone().expect("the result line");
    assert_eq!(r.kind, ResultKind::Warning, "{}", r.text);
    assert_eq!(
        r.text,
        format!("uploaded report.pdf \u{b7} copied \u{b7} {undelivered}")
    );
    assert_eq!(r.link.as_deref(), Some("https://go.test/abc"));
    let row = h.app.ui.data.order(id).unwrap();
    assert_eq!(row.artifacts.len(), 1);
    assert_eq!(
        row.artifacts[0].short_url.as_deref(),
        Some("https://go.test/abc")
    );
    assert_eq!(h.order("tk-art").status, OrderStatus::InProgress);

    // A missing file is refused before the dialog.
    h.key(KeyCode::Char('U'));
    h.chars("/nonexistent/file.pdf");
    h.key(KeyCode::Enter);
    assert!(h.result(ResultKind::Refused).contains("nonexistent"));
    // The form is back as typed, the refusal under the path; Esc asks,
    // Discard drops it.
    assert_eq!(h.form().get("path"), "/nonexistent/file.pdf");
    assert!(h.error_under("path").unwrap().contains("nonexistent"));
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('1'));
    h.closed_quietly();

    // A relative path is taken from the order's project directory.
    let dev = h.order("tk-art").dev_path.expect("scaffolded");
    std::fs::create_dir_all(&dev).unwrap();
    std::fs::write(Path::new(&dev).join("summary.txt"), "hello").unwrap();
    h.key(KeyCode::Char('U'));
    h.chars("summary.txt");
    h.key(KeyCode::Enter);
    let text = h.dialog_text();
    let want = std::fs::canonicalize(Path::new(&dev).join("summary.txt")).unwrap();
    assert!(text.contains(&want.display().to_string()), "{text}");
    assert!(text.contains("5 B"), "{text}");
}

// A delivered order has its full package: the artifact is an extra and
// the line is green, as is the dialog, which has no warning.
#[test]
fn an_artifact_for_a_delivered_order_is_a_plain_result() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    let (_, pkg) = with_checked_package(&mut h, "tk-extra", PackageKind::Full);
    packages::sent(
        &h.app.ctx,
        Some("tk-extra"),
        &pkg,
        Channel::Phone,
        None,
        true,
    )
    .unwrap();
    h.app.refresh();
    let file = h._dir.path().join("demo.mp4");
    std::fs::write(&file, "video").unwrap();

    h.key(KeyCode::Char('U'));
    h.chars(&file.display().to_string());
    h.key(KeyCode::Enter);
    let text = h.dialog_text();
    assert!(!text.contains("warning"), "{text}");
    h.key(KeyCode::Char('1'));
    let job = upload_job(&mut h);
    run_upload(&mut h, job);
    let r = h.app.ui.result.clone().expect("the result line");
    assert_eq!(r.kind, ResultKind::Done, "{}", r.text);
    assert_eq!(r.text, "uploaded demo.mp4 \u{b7} copied");
    assert_eq!(h.order("tk-extra").status, OrderStatus::Delivered);
}

#[test]
fn a_refused_form_keeps_what_was_typed() {
    let mut h = Harness::new();
    let id = h.register("tk-typo", Some(1000));
    h.deliver(id);
    h.key(KeyCode::Char('p'));
    h.key(KeyCode::Char('2'));
    h.backspaces(10);
    h.chars("2026-09-02");
    h.key(KeyCode::Tab);
    h.backspaces(5);
    h.chars("12x");
    h.key(KeyCode::Enter);
    let text = h.result(ResultKind::Refused);
    assert!(text.starts_with("invalid_input: "), "{text}");
    assert!(text.contains("12x"), "{text}");
    assert_eq!(h.order("tk-typo").status, OrderStatus::Delivered);
    assert_eq!(h.form().get("date"), "2026-09-02");
    assert_eq!(h.form().get("amount"), "12x");
    assert_eq!(
        h.error_under("amount").as_deref(),
        Some("invalid amount \"12x\", want e.g. 800 or 800.50")
    );
    // Fixed, it goes through and is not reopened.
    h.key(KeyCode::Backspace);
    h.key(KeyCode::Enter);
    h.done("tk-typo is paid");
    assert_eq!(h.order("tk-typo").price_minor, Some(1200));
}

#[test]
fn pastes_type_text_and_never_run_keys() {
    let mut h = Harness::new();
    h.register("tk-paste", Some(1000));
    // In the list a paste does nothing: no `s`, `x` or `A` runs.
    h.app.ui.handle_paste("start x Archive\ny");
    assert_eq!(h.app.ui.dialog, None);
    assert_eq!(h.order("tk-paste").status, OrderStatus::Queued);
    // Into the cancel form: the newline does not submit, `y` is text.
    h.key(KeyCode::Char('x'));
    h.app.ui.handle_paste("client left\ny\n");
    assert_eq!(h.form().get("reason"), "client left y");
    assert_eq!(h.order("tk-paste").status, OrderStatus::Queued);
    // Nor into a dialog: a pasted digit chooses nothing.
    h.key(KeyCode::Enter);
    h.app.ui.handle_paste("1");
    assert!(h.app.ui.dialog.is_some());
    h.key(KeyCode::Esc);
    assert_eq!(h.order("tk-paste").status, OrderStatus::Queued);
    // Into the filter.
    h.key(KeyCode::Char('f'));
    assert_eq!(h.app.ui.focus, Focus::Input(InputMode::Filter));
    h.app.ui.handle_paste("tk-pa\n");
    assert_eq!(h.app.ui.filter(), "tk-pa");
    // Chords type nothing into the filter; Ctrl+U clears it.
    h.ctrl('h');
    h.route(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
    assert_eq!(h.app.ui.filter(), "tk-pa");
    h.ctrl('u');
    assert_eq!(h.app.ui.filter(), "");
}

// ---- every form: a refused value shows under its field, nothing written ----

// The refusal is red, code first; the form is back with the message under
// `label` and the focus on it.
fn refused_under(h: &mut Harness, label: &str, says: &str) {
    let r = h.result(ResultKind::Refused);
    assert!(r.contains(says), "{says:?} in {r:?}");
    let under = h
        .error_under(label)
        .unwrap_or_else(|| panic!("no error under {label}: {:?}", h.form().fields));
    assert!(r.contains(&under), "{under:?} is gig-core's message {r:?}");
    let f = h.form();
    if !f.field(label).unwrap().locked {
        assert_eq!(f.fields[f.focus].label, label);
    }
}

// The form's own check catches most values before any call; gig-core
// still decides, and its refusal names the field. This submits the docked
// form as `form_key` does once its checks pass, so a value only gig-core
// refuses reaches it with the form waiting to come back; the call then
// runs as the app runs every call.
fn submit_past_checks(h: &mut Harness, action: impl Fn(&Form) -> Action) {
    let form = h.app.ui.form.take().expect("a docked form");
    let call = action(&form);
    h.app.ui.last_form = Some(form);
    assert_eq!(h.app.settle(Outcome::Act(Effect::Call(call))), None);
}

#[test]
fn the_paid_form_refuses_a_date_under_it() {
    let mut h = Harness::new();
    let id = h.register("tk-date", Some(1000));
    h.deliver(id);
    h.key(KeyCode::Char('p'));
    h.key(KeyCode::Char('2'));
    h.backspaces(10);
    h.chars("2026-13-45");
    // Leaving the field checks it with gig-core's parser, before submit.
    h.key(KeyCode::Tab);
    assert!(h
        .error_under("date")
        .unwrap()
        .starts_with("invalid date \"2026-13-45\""));
    h.ctrl('s');
    refused_under(&mut h, "date", "invalid date");
    assert_eq!(h.order("tk-date").status, OrderStatus::Delivered);
    assert_eq!(h.order("tk-date").paid_at, None);
    // gig-core's own refusals of the date and the amount land there too.
    let paid = |f: &Form| Action::Paid {
        slug: "tk-date".into(),
        date: f.get("date"),
        amount: f.get("amount"),
    };
    submit_past_checks(&mut h, paid);
    refused_under(&mut h, "date", "invalid date \"2026-13-45\"");
    h.backspaces(10);
    h.chars(&clock::today());
    h.key(KeyCode::Tab);
    h.backspaces(10);
    h.chars("-8");
    submit_past_checks(&mut h, paid);
    refused_under(&mut h, "amount", "amount must not be negative");
    assert_eq!(h.order("tk-date").paid_at, None);
}

#[test]
fn the_price_form_puts_gig_cores_refusal_under_the_amount() {
    let mut h = Harness::new();
    h.register("tk-neg", Some(1000));
    h.key(KeyCode::Char('$'));
    h.backspaces(10);
    // A negative amount is refused under it before any call.
    h.chars("-5");
    h.key(KeyCode::Enter);
    h.chars("discount");
    h.key(KeyCode::Enter);
    refused_under(&mut h, "amount", "price must not be negative");
    assert_eq!(h.form().get("reason"), "discount");
    assert_eq!(h.order("tk-neg").price_minor, Some(1000));
    // A price change needs its reason.
    h.backspaces(2);
    h.chars("5");
    h.key(KeyCode::Tab);
    h.backspaces(8);
    h.ctrl('s');
    refused_under(&mut h, "reason", "reason is empty");
    assert_eq!(h.order("tk-neg").price_minor, Some(1000));
    // An empty amount is refused before any call; the focus is on it.
    h.chars("discount");
    h.key(KeyCode::BackTab);
    h.backspaces(2);
    h.ctrl('s');
    refused_under(&mut h, "amount", "invalid amount \"\"");
    assert_eq!(h.order("tk-neg").price_minor, Some(1000));
    // gig-core's own refusals of the price and the reason.
    let price = |f: &Form| Action::Price {
        slug: "tk-neg".into(),
        amount: f.get("amount"),
        reason: f.get("reason"),
    };
    h.chars("-5");
    submit_past_checks(&mut h, price);
    refused_under(&mut h, "amount", "price must not be negative");
    h.backspaces(2);
    h.chars("5");
    h.key(KeyCode::Tab);
    h.backspaces(8);
    h.chars(" ");
    submit_past_checks(&mut h, price);
    refused_under(&mut h, "reason", "reason is empty");
    assert_eq!(h.order("tk-neg").price_minor, Some(1000));
}

#[test]
fn the_cancel_form_puts_gig_cores_refusal_under_the_reason() {
    let mut h = Harness::new();
    h.register("tk-cancel", Some(1000));
    h.key(KeyCode::Char('x'));
    h.chars("  ");
    submit_past_checks(&mut h, |f| Action::Cancel {
        slug: "tk-cancel".into(),
        reason: f.get("reason"),
    });
    refused_under(&mut h, "reason", "reason is empty");
    assert_eq!(h.order("tk-cancel").status, OrderStatus::Queued);
}

#[test]
fn the_paid_form_refuses_a_negative_amount() {
    let mut h = Harness::new();
    let id = h.register("tk-negpaid", Some(80_000));
    h.deliver(id);
    h.key(KeyCode::Char('p'));
    h.key(KeyCode::Char('2'));
    h.key(KeyCode::Tab);
    h.backspaces(10);
    h.chars("-800");
    h.ctrl('s');
    refused_under(&mut h, "amount", "amount must not be negative");
    let o = h.order("tk-negpaid");
    assert_eq!(
        (o.status, o.price_minor),
        (OrderStatus::Delivered, Some(80_000))
    );
}

#[test]
fn the_change_form_refuses_a_delta_that_has_no_price_or_goes_below_zero() {
    let mut h = Harness::new();
    h.register("tk-noprice", None);
    h.key(KeyCode::Char('c'));
    h.chars("more pages");
    h.key(KeyCode::Tab);
    h.backspaces(1);
    h.chars("-5");
    h.ctrl('s');
    refused_under(&mut h, "price delta", "has no price to change");
    assert_eq!(h.order("tk-noprice").price_minor, None);
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('1'));
    let id = h.register("tk-small", Some(80_000));
    h.app.ui.selected = Some(id);
    h.key(KeyCode::Char('c'));
    h.chars("drop most");
    h.key(KeyCode::Tab);
    h.backspaces(1);
    h.chars("-1000");
    h.ctrl('s');
    refused_under(&mut h, "price delta", "price must not be negative");
    assert_eq!(h.order("tk-small").price_minor, Some(80_000));
}

#[test]
fn the_change_form_refuses_an_empty_description_and_a_bad_delta() {
    let mut h = Harness::new();
    let id = h.register("tk-chg", Some(1000));
    h.key(KeyCode::Char('c'));
    h.key(KeyCode::Tab);
    h.key(KeyCode::Enter);
    refused_under(&mut h, "description", "description is empty");
    h.chars("x");
    h.key(KeyCode::Tab);
    h.backspaces(1);
    h.chars("2o");
    h.ctrl('s');
    refused_under(&mut h, "price delta", "invalid amount \"2o\"");
    assert!(h
        .app
        .ui
        .data
        .order(id)
        .unwrap()
        .requirement_changes
        .is_empty());
    assert_eq!(h.order("tk-chg").price_minor, Some(1000));
}

#[test]
fn the_note_form_refuses_an_empty_note() {
    let mut h = Harness::new();
    h.register("tk-note", None);
    let before = h.order("tk-note").notes;
    h.key(KeyCode::Char('n'));
    // Enter breaks the line in the note; only blank lines were typed.
    h.key(KeyCode::Enter);
    h.chars("  ");
    h.ctrl('s');
    refused_under(&mut h, "text", "note is empty");
    assert_eq!(h.order("tk-note").notes, before);
}

#[test]
fn the_scorecard_form_refuses_counts_under_them() {
    let mut h = Harness::new();
    let id = h.register("tk-sc", Some(1000));
    h.deliver(id);
    h.paid("tk-sc");
    h.key(KeyCode::Char('k'));
    // A word is caught by the whole-number check before any call ...
    h.key(KeyCode::Tab);
    h.key(KeyCode::Tab);
    h.backspaces(1);
    h.chars("many");
    h.ctrl('s');
    refused_under(&mut h, "cleanups", "cleanups must be a whole number");
    // ... a negative count by gig-core's scorecard.
    h.backspaces(4);
    h.chars("1");
    h.key(KeyCode::BackTab);
    h.key(KeyCode::BackTab);
    h.backspaces(1);
    h.chars("-1");
    h.ctrl('s');
    refused_under(&mut h, "decisions", "decisions must not be negative");
    assert_eq!(h.app.ui.data.order(id).unwrap().scorecard, None);
}

// Every message gig-core words after a scorecard field lands under it.
#[test]
fn the_scorecard_form_puts_each_count_refusal_under_its_field() {
    for (label, typed, says) in [
        ("repeat qs", "-1", "repeat_questions must not be negative"),
        ("cleanups", "-3", "cleanups must not be negative"),
        (
            "report reworks",
            "-2",
            "report_reworks must not be negative",
        ),
    ] {
        let mut h = Harness::new();
        let id = h.register("tk-counts", Some(1000));
        h.deliver(id);
        h.paid("tk-counts");
        h.key(KeyCode::Char('k'));
        while h.form().fields[h.form().focus].label != label {
            h.key(KeyCode::Tab);
        }
        h.backspaces(3);
        h.chars(typed);
        h.ctrl('s');
        refused_under(&mut h, label, says);
        assert_eq!(h.app.ui.data.order(id).unwrap().scorecard, None, "{label}");
    }
}

// The score is a 1..5 select; a score gig-core refuses still lands under it.
#[test]
fn the_scorecard_form_puts_gig_cores_score_refusal_under_the_score() {
    let mut h = Harness::new();
    let id = h.register("tk-score", Some(1000));
    h.deliver(id);
    h.paid("tk-score");
    h.key(KeyCode::Char('k'));
    submit_past_checks(&mut h, |f| Action::Scorecard {
        slug: "tk-score".into(),
        decisions: f.get("decisions"),
        repeat_questions: f.get("repeat qs"),
        cleanups: f.get("cleanups"),
        report_reworks: f.get("report reworks"),
        score: "7".into(),
        note: f.get("note"),
    });
    refused_under(&mut h, "score", "score must be 1..5");
    assert_eq!(h.app.ui.data.order(id).unwrap().scorecard, None);
}

#[test]
fn the_new_order_form_refuses_under_the_field_gig_core_names() {
    let mut h = Harness::new();
    // A price that does not parse: refused before any call.
    h.key(KeyCode::Char('N'));
    h.chars("tk-fresh");
    h.key(KeyCode::Tab);
    h.chars("Fresh");
    h.key(KeyCode::Tab);
    h.chars("12x");
    h.key(KeyCode::Tab);
    assert!(h.error_under("price").is_some(), "checked on leaving");
    h.ctrl('s');
    refused_under(&mut h, "price", "invalid amount \"12x\"");
    // A blank title is refused under it, before any call.
    h.key(KeyCode::BackTab);
    h.backspaces(5);
    h.chars("  ");
    h.key(KeyCode::Tab);
    h.backspaces(3);
    h.ctrl('s');
    refused_under(&mut h, "title", "title is empty");
    h.backspaces(2);
    h.chars("Fresh");
    // gig-core refuses a slug whose project directory is already there.
    let dev = h.app.ctx.config.general.dev_root.join("tk-fresh");
    std::fs::create_dir_all(&dev).unwrap();
    h.key(KeyCode::Backspace);
    h.ctrl('s');
    refused_under(&mut h, "slug", "already exists; pass --adopt");
    assert!(h.app.ui.data.orders.is_empty(), "nothing registered");
    assert_eq!(std::fs::read_dir(&dev).unwrap().count(), 0);
    std::fs::remove_dir(&dev).unwrap();
    // gig-core's own refusals of the title, the price and the type.
    let new_order = |title: &'static str, price: &'static str, project_type: &'static str| {
        move |f: &Form| {
            Action::NewOrder(actions::NewOrder {
                slug: f.get("slug"),
                title: title.into(),
                price: price.into(),
                project_type: project_type.into(),
                ..actions::NewOrder::default()
            })
        }
    };
    submit_past_checks(&mut h, new_order(" ", "", "tool"));
    refused_under(&mut h, "title", "title is empty");
    submit_past_checks(&mut h, new_order("Fresh", "-5", "tool"));
    refused_under(&mut h, "price", "price must not be negative");
    submit_past_checks(&mut h, new_order("Fresh", "", "poster"));
    refused_under(&mut h, "type", "poster");
    assert!(h.app.ui.data.orders.is_empty(), "nothing registered");
    assert!(!dev.exists());
}

#[test]
fn the_draft_and_promote_forms_refuse_a_taken_slug() {
    let mut h = Harness::new();
    h.register("tk-order", None);
    // gig-core's drafts::new refuses the slug of an order.
    h.key(KeyCode::Char('D'));
    h.chars("tk-order");
    h.ctrl('s');
    refused_under(&mut h, "slug", "an order named tk-order already exists");
    assert_eq!(h.app.ui.data.drafts.len(), 0);
    h.key(KeyCode::Esc);
    h.key(KeyCode::Char('1'));
    // A draft to promote, whose project directory is already taken: the
    // refusal sits under the locked slug, and the draft stays open.
    drafts_new(&h.app.ctx, "tk-promo");
    h.app.refresh();
    let id = h.app.ui.data.open_drafts().next().unwrap().id;
    h.app.ui.selected_draft = Some(id);
    std::fs::create_dir_all(h.app.ctx.config.general.dev_root.join("tk-promo")).unwrap();
    h.key(KeyCode::Char('P'));
    h.ctrl('s');
    refused_under(&mut h, "slug", "already exists");
    assert!(h.form().field("slug").unwrap().locked);
    assert_eq!(h.app.ui.data.open_drafts().count(), 1);
    assert_eq!(h.app.ui.data.orders.len(), 1);
    // A draft directory left on disk without its row: gig-core refuses the
    // new draft's slug.
    h.key(KeyCode::Esc);
    h.closed_quietly();
    std::fs::create_dir_all(h.app.ctx.config.general.drafts_dir().join("tk-stray")).unwrap();
    h.key(KeyCode::Char('D'));
    h.chars("tk-stray");
    h.ctrl('s');
    refused_under(&mut h, "slug", "tk-stray already exists");
    // A type gig-core does not know lands under the type select.
    submit_past_checks(&mut h, |f| Action::NewDraft {
        slug: "tk-typed".into(),
        title: f.get("title"),
        material: f.get("material"),
        project_type: "poster".into(),
    });
    refused_under(&mut h, "type", "unknown ProjectType: \"poster\"");
    assert_eq!(h.app.ui.data.drafts.len(), 1);
}

// The draft was dropped elsewhere (the CLI, an agent) while its promote
// form was open: gig-core refuses the slug, which names the draft.
#[test]
fn promoting_a_draft_dropped_meanwhile_is_refused_under_the_slug() {
    let mut h = Harness::new();
    drafts_new(&h.app.ctx, "tk-gone");
    h.app.refresh();
    let id = h.app.ui.data.open_drafts().next().unwrap().id;
    h.app.ui.selected_draft = Some(id);
    h.key(KeyCode::Char('P'));
    gig_core::services::drafts::drop(&h.app.ctx, "tk-gone", "no budget", true).unwrap();
    h.ctrl('s');
    refused_under(&mut h, "slug", "draft tk-gone is dropped");
    assert!(h.app.ui.data.orders.is_empty());
}

#[test]
fn the_artifact_form_refuses_a_path_under_it() {
    let mut h = Harness::new();
    let bin = h._dir.path().join("no-baidupcs-go-here");
    with_uploaders(&mut h, &bin);
    let id = h.register("tk-dir", None);
    orders::start(&h.app.ctx, Some("tk-dir")).unwrap();
    h.app.refresh();
    h.app.ui.selected = Some(id);
    // An empty path is refused before any call.
    h.key(KeyCode::Char('U'));
    h.key(KeyCode::Enter);
    refused_under(&mut h, "path", "path is empty");
    // A directory is not a file to send.
    let dir = h._dir.path().join("a-directory");
    std::fs::create_dir_all(&dir).unwrap();
    h.chars(&dir.display().to_string());
    h.key(KeyCode::Enter);
    refused_under(&mut h, "path", "is not a regular file");
    // Nor is a file that is not there.
    h.chars("/missing.pdf");
    h.key(KeyCode::Enter);
    refused_under(&mut h, "path", "missing.pdf is not accessible");
    assert!(h.app.ui.data.order(id).unwrap().artifacts.is_empty());
    // A closed order is no fault of the path: the line says so, and no
    // field is marked.
    std::fs::write(dir.join("fine.pdf"), "pdf").unwrap();
    h.backspaces("missing.pdf".len());
    h.chars("fine.pdf");
    orders::cancel(&h.app.ctx, Some("tk-dir"), "gone", true).unwrap();
    h.key(KeyCode::Enter);
    let r = h.result(ResultKind::Refused);
    assert!(r.starts_with("invalid_state: "), "{r}");
    assert!(h.form().fields.iter().all(|f| f.error.is_none()));
}

fn drafts_new(ctx: &Ctx, slug: &str) {
    gig_core::services::drafts::new(ctx, slug, Some("Promo"), None, None).unwrap();
}
