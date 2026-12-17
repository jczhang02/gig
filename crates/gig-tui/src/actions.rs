//! Order and draft actions (TUI-SPEC section 5): the forms and numbered
//! dialogs the commands open, what a submitted form or a chosen option
//! turns into, and the gig-core call behind it.
//!
//! Everything here is terminal-free so tests can drive it with key events and
//! a `Ctx`: handlers return an `Effect`, and `App` carries out the effects
//! that need the terminal ($EDITOR, clipboard, uploads). Every service call
//! passes the order's slug as the key; `None` would resolve the TUI's own
//! cwd.

use crate::app::UiState;
use crate::data::OrderRow;
use crate::dialog::{Dialog, Fact, Then, Tone};
use crate::dock::ResultLine;
use crate::form::{Field, Form, FormKey};
use crate::upload::{self, UploadJob, UploadKind};
use crate::views::status_word;
use gig_core::clock::{self, Zone};
use gig_core::config::Delivery;
use gig_core::delivery::{DryRunUploader, UploaderName};
use gig_core::models::{Channel, Draft, OrderStatus, PackageKind, ProjectType};
use gig_core::money::{format_minor, parse_amount};
use gig_core::repo::orders as repo_orders;
use gig_core::services::{archive, artifacts, drafts, orders, packages, validate_slug, Ctx};
use gig_core::{Error, Field as CoreField, Result};
use std::path::PathBuf;

/// Which form is docked, and the order it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormKind {
    Paid {
        slug: String,
    },
    Price {
        slug: String,
    },
    Change {
        slug: String,
    },
    Note {
        slug: String,
    },
    Scorecard {
        slug: String,
    },
    Cancel {
        slug: String,
    },
    /// `/sent` after the channel dialog: the optional note.
    SentNote {
        slug: String,
        package_id: String,
        channel: String,
    },
    /// `U`: the file path.
    Artifact {
        slug: String,
    },
    NewOrder,
    NewDraft,
}

/// One gig-core call with the raw form input; parsing happens in `run` so
/// parse refusals (`invalid_input`) surface like any other refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Start {
        slug: String,
    },
    Paid {
        slug: String,
        date: String,
        amount: String,
    },
    Price {
        slug: String,
        amount: String,
        reason: String,
    },
    Change {
        slug: String,
        description: String,
        delta: String,
    },
    Note {
        slug: String,
        text: String,
    },
    Scorecard {
        slug: String,
        decisions: String,
        repeat_questions: String,
        cleanups: String,
        report_reworks: String,
        score: String,
        note: String,
    },
    /// Only built from the cancel dialog; runs `cancel(yes=true)`.
    Cancel {
        slug: String,
        reason: String,
    },
    ArchivePreview {
        slug: String,
    },
    /// `/upload` after the package dialog: dry run, then the uploader
    /// dialog.
    UploadPreview {
        slug: String,
        package_id: String,
    },
    /// `/sent` after the package dialog: dry run, then the channel dialog.
    SentPreview {
        slug: String,
        package_id: String,
    },
    /// Only built from the note form after the channel dialog; runs
    /// `packages::sent(yes=true)`.
    MarkSent(MarkSent),
    /// `U` after the path form: dry run, then the uploader dialog.
    ArtifactPreview {
        slug: String,
        path: String,
    },
    NewOrder(NewOrder),
    NewDraft {
        slug: String,
        title: String,
        material: String,
        project_type: String,
    },
}

/// Fields of the New order form (TUI-SPEC section 5 `/new`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewOrder {
    pub slug: String,
    pub title: String,
    pub price: String,
    pub project_type: String,
    pub material: String,
    pub platform: String,
    pub client_words: String,
    pub from_draft: bool,
}

/// Input of `/sent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkSent {
    pub slug: String,
    pub package_id: String,
    /// `phone` or `other`; oss, pan and folder go through `/upload`.
    pub channel: String,
    pub note: String,
}

/// What the app loop must do after a key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    Refresh,
    /// Run a gig-core call (`perform`), then refresh.
    Call(Action),
    /// Ctrl+E: open $EDITOR on field `index` of the docked form.
    EditField(usize),
    /// Open $EDITOR on a file in place (JOB.md), then refresh.
    EditFile(PathBuf),
    /// Put a link on the clipboard, or show it when there is none.
    Copy(String),
    /// Build the job's uploader and start the upload on the worker thread;
    /// its result line comes when it ends (`App::upload`).
    Upload(UploadJob),
}

/// Choices of the project type select, as gig-core spells them.
fn project_types() -> Vec<&'static str> {
    ProjectType::ALL.iter().map(|t| t.as_str()).collect()
}

/// The draft type select also allows "none".
const NO_TYPE: &str = "none";

// The form docks in place of the input box and takes every key, as a
// dialog does.
pub fn open(ui: &mut UiState, form: Form) {
    ui.dialog = None;
    ui.focus = crate::dock::Focus::List;
    ui.command.clear();
    ui.form = Some(form);
}

fn price_fact(o: &gig_core::models::Order, rest: String) -> Fact {
    match o.price_minor {
        Some(p) => Fact::new(
            format!("{} {}", crate::text::money(p), o.currency),
            Tone::Text,
        )
        .and(format!("  {rest}"), Tone::Muted),
        None => Fact::new(format!("no price recorded \u{b7} {rest}"), Tone::Muted),
    }
}

// A delivered order starts a revision, as `orders::start` does, so the
// title says which of the two `1` does.
pub fn start_dialog(r: &OrderRow) -> Dialog {
    let o = &r.order;
    let days = r.days_in_status.map_or(String::new(), |d| format!(" {d}d"));
    let (title, question) = if o.status == OrderStatus::Delivered {
        ("Start a revision", "Start a revision of this order?")
    } else {
        ("Start work", "Start this order?")
    };
    Dialog::new(title, question)
        .target(&o.slug, &o.title)
        .fact(price_fact(
            o,
            format!(
                "{}{days} \u{b7} moves to in progress",
                status_word(o.status)
            ),
        ))
        .choice(
            "Start",
            Then::Call(Action::Start {
                slug: o.slug.clone(),
            }),
        )
        .choice("No", Then::Nothing)
}

// Yes records the date shown, so what was read is what is written.
pub fn paid_dialog(r: &OrderRow, today: &str) -> Dialog {
    let o = &r.order;
    let mut rest = format!("paid today, {today}");
    if let Some(p) = o.price_minor {
        let home = crate::data::money::take_home(p, o.cut_ratio);
        rest.push_str(&format!(" \u{b7} take-home {}", crate::text::money(home)));
    }
    Dialog::new("Record payment", "Record this payment?")
        .target(&o.slug, &o.title)
        .fact(price_fact(o, rest))
        .choice(
            "Yes",
            Then::Call(Action::Paid {
                slug: o.slug.clone(),
                date: today.to_string(),
                amount: String::new(),
            }),
        )
        .choice("Change the amount or date", Then::Form(paid_form(r, today)))
        .choice("No", Then::Nothing)
}

pub fn cancel_dialog(slug: &str, title: &str, reason: &str) -> Dialog {
    Dialog::new("Cancel order", "Cancel this order?")
        .target(slug, title)
        .fact(Fact::new(reason.trim(), Tone::Text))
        .fact(Fact::new(
            "The project directory stays; archive it later.",
            Tone::Muted,
        ))
        .choice(
            "Cancel the order",
            Then::Call(Action::Cancel {
                slug: slug.to_string(),
                reason: reason.to_string(),
            }),
        )
        .choice("Keep it", Then::Nothing)
        .danger()
}

// Quitting ends the process and the upload with it, so the safe option
// comes first and takes Esc; a form that was open comes back with Wait.
// The spinner row above the dialog says what is going out.
pub fn quit_dialog(running: &upload::Running, title: Option<&str>, form: Option<Form>) -> Dialog {
    let wait = form.map_or(Then::Nothing, Then::Form);
    Dialog::new(
        "Quit during an upload",
        "The upload stops if gig quits now.",
    )
    .target(running.job.slug(), title.unwrap_or(""))
    .choice("Wait for the upload", wait)
    .choice("Quit anyway (the upload stops)", Then::Quit)
    .esc_chooses(0)
}

pub fn discard_dialog(form: Form) -> Dialog {
    Dialog::new("Discard changes", "Discard what was typed?")
        .fact(Fact::new(form.title.clone(), Tone::Muted))
        .choice("Discard", Then::Nothing)
        .choice("Keep editing", Then::Form(form))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendStep {
    Upload,
    Sent,
}

pub fn package_pick(r: &OrderRow, step: SendStep) -> Dialog {
    let o = &r.order;
    let title = match step {
        SendStep::Upload => "Upload a package",
        SendStep::Sent => "Mark a package sent",
    };
    let mut d = Dialog::new(title, "Which package?").target(&o.slug, &o.title);
    for p in upload::checked_packages(r) {
        let files = p
            .file_count
            .map_or(String::new(), |n| format!(" \u{b7} {n} files"));
        let then = match step {
            SendStep::Upload => Action::UploadPreview {
                slug: o.slug.clone(),
                package_id: p.package_id.clone(),
            },
            SendStep::Sent => Action::SentPreview {
                slug: o.slug.clone(),
                package_id: p.package_id.clone(),
            },
        };
        d = d.choice(
            format!("{} \u{b7} {}{files}", p.package_id, p.kind),
            Then::Call(then),
        );
    }
    d.choice("No", Then::Nothing)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sending {
    pub slug: String,
    pub title: String,
    pub package_id: String,
    pub kind: PackageKind,
    pub size: u64,
    pub status: OrderStatus,
    pub warnings: Vec<String>,
}

impl Sending {
    fn facts(&self, d: Dialog) -> Dialog {
        let after = upload::state_after(self.status, self.kind);
        let order = if after == self.status {
            format!("the order stays {}", status_word(after))
        } else {
            format!("the order becomes {}", status_word(after))
        };
        let mut d = d
            .target(&self.slug, &self.title)
            .fact(Fact::new(self.package_id.clone(), Tone::Text))
            .fact(Fact::new(
                format!(
                    "{} \u{b7} {} \u{b7} {order}",
                    self.kind,
                    upload::human_size(self.size)
                ),
                Tone::Muted,
            ));
        for w in &self.warnings {
            d = d.fact(Fact::labelled("warning", w.clone(), Tone::Warning));
        }
        d
    }
}

fn uploader_choice(name: &str) -> String {
    match UploaderName::parse(name) {
        Ok(UploaderName::Folder(_)) => format!("Copy into {name}"),
        _ => format!("Upload with {name}"),
    }
}

pub fn upload_dialog(s: &Sending, uploaders: &[String]) -> Dialog {
    let mut d = s.facts(Dialog::new(
        "Upload a package",
        "Send it with which uploader?",
    ));
    for u in uploaders {
        let job = UploadJob::new(
            UploadKind::Package {
                slug: s.slug.clone(),
                package_id: s.package_id.clone(),
            },
            u,
        );
        d = d.choice(uploader_choice(u), Then::Upload(job));
    }
    d.choice("No", Then::Nothing)
}

pub fn sent_dialog(s: &Sending) -> Dialog {
    let note = |channel: &str| Then::Form(sent_note_form(&s.slug, &s.package_id, channel));
    s.facts(Dialog::new(
        "Mark a package sent",
        "How did it reach the client?",
    ))
    .choice("Phone", note("phone"))
    .choice("Other", note("other"))
    .choice("No", Then::Nothing)
}

pub fn artifact_dialog(
    slug: &str,
    title: &str,
    path: &str,
    size: u64,
    uploaders: &[String],
) -> Dialog {
    let mut d = Dialog::new("Upload an artifact", "Send it with which uploader?")
        .target(slug, title)
        .fact(Fact::new(path, Tone::Text))
        .fact(Fact::new(
            format!(
                "{} \u{b7} the order status does not change",
                upload::human_size(size)
            ),
            Tone::Muted,
        ));
    for u in uploaders {
        let job = UploadJob::new(
            UploadKind::Artifact {
                slug: slug.to_string(),
                path: path.into(),
            },
            u,
        );
        d = d.choice(uploader_choice(u), Then::Upload(job));
    }
    d.choice("No", Then::Nothing)
}

fn listed(items: &[String], total: usize) -> String {
    if total == 0 {
        return "none".into();
    }
    format!("{total} \u{b7} {}", items.join(", "))
}

// The dashboard never archives (TUI-SPEC section 6): the agent does, so
// the report has nothing to choose but OK.
pub fn archive_dialog(r: &archive::ArchiveReport) -> Dialog {
    let o = &r.order;
    let mut d = Dialog::new(
        "Archive preview",
        "Have the agent archive this order; the dashboard moves no files.",
    )
    .target(&o.slug, &o.title);
    match (&r.source, &r.destination) {
        (Some(s), Some(to)) => {
            d = d
                .fact(Fact::labelled("from", s.clone(), Tone::Text))
                .fact(Fact::labelled("to", to.clone(), Tone::Text));
        }
        (Some(s), None) => d = d.fact(Fact::labelled("purge", s.clone(), Tone::Text)),
        _ => {}
    }
    for b in &r.blockers {
        d = d.fact(Fact::labelled("blocked", b.clone(), Tone::Refused));
    }
    let large: Vec<String> = r
        .large_files
        .iter()
        .map(|f| format!("{} ({})", f.path, upload::human_size(f.bytes)))
        .collect();
    d = d
        .fact(Fact::labelled(
            "dirty",
            listed(&r.git_dirty, r.git_dirty_total),
            Tone::Text,
        ))
        .fact(Fact::labelled(
            "large",
            listed(&large, r.large_files_total),
            Tone::Text,
        ))
        .fact(Fact::labelled(
            "unsent",
            listed(&r.unsent_packages, r.unsent_packages.len()),
            Tone::Text,
        ));
    for w in &r.warnings {
        d = d.fact(Fact::labelled("warning", w.clone(), Tone::Warning));
    }
    d.choice("OK", Then::Nothing)
}

// Detail's items (TUI-SPEC 3.2): a package offers what can be done with
// it from here. While an upload runs, Upload is left out, as the `u` hint
// leaves the Next line, and a warning says why.
pub fn detail_package_dialog(
    r: &OrderRow,
    p: &gig_core::models::Package,
    running: Option<&upload::Running>,
    zone: &Zone,
) -> Dialog {
    let o = &r.order;
    let checked = p.status == gig_core::models::PackageStatus::Checked;
    let link = package_link(p);
    let question = match (checked, link) {
        (true, _) => "Send it to the client?",
        (false, Some(_)) => "Copy its link?",
        (false, None) if folder_package(p) => "A Folder Copy has no link.",
        (false, None) => "It has no link to copy.",
    };
    let mut facts = vec![p.kind.to_string(), p.status.to_string()];
    if let Some(c) = p.channel {
        let day = p
            .sent_at
            .as_deref()
            .and_then(|s| crate::data::day_part(s, zone));
        facts.push(match day {
            Some(d) => format!("{c} {d}"),
            None => c.to_string(),
        });
    }
    if let Some(n) = p.file_count {
        facts.push(format!("{n} {}", if n == 1 { "file" } else { "files" }));
    }
    let mut d = Dialog::new("Client package", question)
        .target(&o.slug, &o.title)
        .fact(Fact::new(p.package_id.clone(), Tone::Text))
        .fact(Fact::new(facts.join(" \u{b7} "), Tone::Muted));
    match (link, &p.remote_url) {
        (Some(l), _) => d = d.fact(Fact::new(l, Tone::Link)),
        (None, Some(path)) if folder_package(p) => d = d.fact(Fact::new(path.clone(), Tone::Muted)),
        _ => {}
    }
    let slug = o.slug.clone();
    let id = p.package_id.clone();
    if checked {
        match running {
            Some(run) => {
                d = d.fact(Fact::labelled(
                    "warning",
                    format!("one upload at a time: {} has not finished", run.job.what()),
                    Tone::Warning,
                ))
            }
            None => {
                d = d.choice(
                    "Upload",
                    Then::Call(Action::UploadPreview {
                        slug: slug.clone(),
                        package_id: id.clone(),
                    }),
                )
            }
        }
        return d
            .choice(
                "Mark sent by hand",
                Then::Call(Action::SentPreview {
                    slug,
                    package_id: id,
                }),
            )
            .choice("No", Then::Nothing);
    }
    match link {
        Some(l) => d
            .choice("Copy link", Then::Copy(l.to_string()))
            .choice("No", Then::Nothing),
        None => d.choice("OK", Then::Nothing),
    }
}

pub fn detail_artifact_dialog(r: &OrderRow, a: &gig_core::models::Artifact, zone: &Zone) -> Dialog {
    let o = &r.order;
    let link = artifact_link(a);
    let question = match link {
        Some(_) => "Copy its link?",
        None if folder_artifact(a) => "A Folder Copy has no link.",
        None => "It has no link to copy.",
    };
    let mut facts = Vec::new();
    if let Some(d) = crate::data::day_part(&a.uploaded_at, zone) {
        facts.push(format!("uploaded {d}"));
    }
    if let Some(u) = &a.uploader {
        facts.push(u.clone());
    }
    let mut d = Dialog::new("Delivery artifact", question)
        .target(&o.slug, &o.title)
        .fact(Fact::new(
            a.local_path
                .clone()
                .unwrap_or_else(|| crate::views::detail::artifact_name(a)),
            Tone::Text,
        ));
    if !facts.is_empty() {
        d = d.fact(Fact::new(facts.join(" \u{b7} "), Tone::Muted));
    }
    match (link, &a.remote_url) {
        (Some(l), _) => d = d.fact(Fact::new(l, Tone::Link)),
        (None, Some(path)) => d = d.fact(Fact::new(path.clone(), Tone::Muted)),
        _ => {}
    }
    match link {
        Some(l) => d
            .choice("Copy link", Then::Copy(l.to_string()))
            .choice("No", Then::Nothing),
        None => d.choice("OK", Then::Nothing),
    }
}

fn offered(delivery: &Delivery) -> Result<Vec<String>> {
    require_uploader(&delivery.uploader, upload::uploader_options(delivery))
}

// A dialog with nothing to choose but No would hide why: no uploader at
// all gives the error a real run gives for an unset one, before any
// dialog.
fn require_uploader(default: &str, names: Vec<String>) -> Result<Vec<String>> {
    if names.is_empty() {
        UploaderName::parse(default)?;
    }
    Ok(names)
}

// Leaving a filled field checks it, so a refused value shows before
// submit; Esc on a changed form asks first, as typing is work to lose.
pub fn form_key(ui: &mut UiState, key: crossterm::event::KeyEvent) -> Effect {
    let Some(form) = ui.form.as_mut() else {
        return Effect::None;
    };
    let from = form.focus;
    let out = form.key(key);
    if form.focus != from {
        check_left(ui, from);
    }
    match out {
        FormKey::None => Effect::None,
        FormKey::Editor(i) => Effect::EditField(i),
        FormKey::Close => {
            match ui.form.take() {
                Some(form) if form.changed() => ui.open_dialog(discard_dialog(form)),
                _ => ui.last_form = None,
            }
            Effect::None
        }
        FormKey::Submit => {
            let Some(form) = ui.form.take() else {
                return Effect::None;
            };
            let kept = form.clone();
            let effect = submit(ui, form);
            // Kept until the call succeeds (see `perform`).
            if matches!(effect, Effect::Call(_)) {
                ui.last_form = Some(kept);
            }
            effect
        }
    }
}

/// A click on form field `i` (a locked field keeps the focus where it
/// is). Leaving a filled field checks it, as Tab does.
pub fn focus_field(ui: &mut UiState, i: usize) {
    let Some(form) = ui.form.as_mut() else {
        return;
    };
    let from = form.focus;
    form.focus_on(i);
    if form.focus != from {
        check_left(ui, from);
    }
}

// An empty field is only reported on submit: tabbing past it is not an
// answer yet.
fn check_left(ui: &mut UiState, from: usize) {
    let Some(form) = ui.form.as_ref() else {
        return;
    };
    let Some(field) = form.fields.get(from) else {
        return;
    };
    if field.value().trim().is_empty() {
        return;
    }
    let error = check(ui, &form.kind, field)
        .err()
        .map(|e| field_message(&e));
    if let Some(f) = ui.form.as_mut().and_then(|f| f.fields.get_mut(from)) {
        f.error = error;
    }
}

// gig-core's messages name the counts by these, not by the form's labels.
const COUNTS: [(&str, &str); 4] = [
    ("decisions", "decisions"),
    ("repeat qs", "repeat_questions"),
    ("cleanups", "cleanups"),
    ("report reworks", "report_reworks"),
];

fn core_name(label: &str) -> Option<&'static str> {
    COUNTS.iter().find(|(l, _)| *l == label).map(|(_, n)| *n)
}

// gig-core's own parsers (and the snapshot's slugs), so a value gig-core
// would refuse is caught before anything is written.
fn check(ui: &UiState, kind: &FormKind, field: &Field) -> Result<()> {
    if field.locked {
        return Ok(());
    }
    let value = field.value();
    let v = value.trim();
    match (kind, field.label.as_str()) {
        (FormKind::NewOrder | FormKind::NewDraft, "slug") => {
            validate_slug(v)?;
            if slug_taken(ui, kind, v) {
                return Err(Error::InvalidInput("slug already exists".into()));
            }
        }
        (FormKind::Price { .. }, "amount") => {
            not_negative("price", parse_amount(v)?)?;
        }
        (_, "amount") if !v.is_empty() => {
            not_negative("amount", parse_amount(v)?)?;
        }
        (_, "price") if !v.is_empty() => {
            not_negative("price", parse_amount(v)?)?;
        }
        (_, "price delta") if !v.is_empty() => {
            parse_amount(v)?;
        }
        (FormKind::NewOrder, "title") if v.is_empty() => {
            return Err(Error::InvalidInput("title is empty".into()));
        }
        (FormKind::Cancel { .. } | FormKind::Price { .. }, "reason") if v.is_empty() => {
            return Err(Error::InvalidInput("reason is empty".into()));
        }
        (FormKind::Paid { .. }, "date") if !v.is_empty() => {
            clock::parse_date(v)?;
        }
        (FormKind::Scorecard { .. }, label) => {
            if let Some(name) = core_name(label) {
                count(name, v)?;
            }
        }
        (FormKind::Artifact { .. }, "path") if v.is_empty() => {
            return Err(Error::InvalidInput("path is empty".into()));
        }
        _ => {}
    }
    Ok(())
}

// gig-core's own words, so the field shows what the CLI would say.
fn not_negative(what: &str, minor: i64) -> Result<()> {
    if minor < 0 {
        return Err(Error::InvalidInput(format!("{what} must not be negative")));
    }
    Ok(())
}

fn slug_taken(ui: &UiState, kind: &FormKind, slug: &str) -> bool {
    match kind {
        FormKind::NewOrder => ui.data.orders.iter().any(|r| r.order.slug == slug),
        FormKind::NewDraft => ui.data.drafts.iter().any(|d| d.slug == slug),
        _ => false,
    }
}

// Without the `invalid input:` gig-core's display adds: the result line
// keeps the code, and the field has few cells.
pub fn field_message(e: &Error) -> String {
    match e.inner() {
        Error::InvalidInput(m) => m.clone(),
        other => other.to_string(),
    }
}

/// Every field checked, each problem set on its field; the first one
/// back for the result line.
fn validate(ui: &UiState, form: &mut Form) -> Option<Error> {
    let mut first = None;
    for i in 0..form.fields.len() {
        let result = check(ui, &form.kind, &form.fields[i]);
        let f = &mut form.fields[i];
        f.error = result.as_ref().err().map(field_message);
        if let (Err(e), None) = (result, &first) {
            first = Some((i, e));
        }
    }
    let (i, e) = first?;
    form.focus_on(i);
    Some(e)
}

/// A submitted form: a call, or (for cancel) the dialog that confirms it.
/// A value gig-core's parsers refuse stops it here, under its field.
fn submit(ui: &mut UiState, mut form: Form) -> Effect {
    if let Some(e) = validate(ui, &mut form) {
        ui.result = Some(ResultLine::refusal(&e));
        ui.form = Some(form);
        return Effect::None;
    }
    let f = |label: &str| form.get(label);
    let action = match &form.kind {
        FormKind::Paid { slug } => Action::Paid {
            slug: slug.clone(),
            date: f("date"),
            amount: f("amount"),
        },
        FormKind::Price { slug } => Action::Price {
            slug: slug.clone(),
            amount: f("amount"),
            reason: f("reason"),
        },
        FormKind::Change { slug } => Action::Change {
            slug: slug.clone(),
            description: f("description"),
            delta: f("price delta"),
        },
        FormKind::Note { slug } => Action::Note {
            slug: slug.clone(),
            text: f("text"),
        },
        FormKind::Scorecard { slug } => Action::Scorecard {
            slug: slug.clone(),
            decisions: f("decisions"),
            repeat_questions: f("repeat qs"),
            cleanups: f("cleanups"),
            report_reworks: f("report reworks"),
            score: f("score"),
            note: f("note"),
        },
        FormKind::Cancel { slug } => {
            let title = ui
                .data
                .orders
                .iter()
                .find(|r| r.order.slug == *slug)
                .map_or(String::new(), |r| r.order.title.clone());
            let d = cancel_dialog(slug, &title, &form.get("reason"));
            // The dialog's Cancel the order may still be refused: the reason
            // form comes back then, as typed.
            ui.last_form = Some(form);
            ui.open_dialog(d);
            return Effect::None;
        }
        FormKind::SentNote {
            slug,
            package_id,
            channel,
        } => Action::MarkSent(MarkSent {
            slug: slug.clone(),
            package_id: package_id.clone(),
            channel: channel.clone(),
            note: f("note"),
        }),
        FormKind::Artifact { slug } => Action::ArtifactPreview {
            slug: slug.clone(),
            path: resolve_artifact_path(ui, slug, &form.get("path")),
        },
        FormKind::NewOrder => Action::NewOrder(NewOrder {
            slug: f("slug"),
            title: f("title"),
            price: f("price"),
            project_type: f("type"),
            material: f("material"),
            platform: f("platform"),
            client_words: f("client words"),
            from_draft: form.field("from draft").is_some_and(Field::is_on),
        }),
        FormKind::NewDraft => Action::NewDraft {
            slug: f("slug"),
            title: f("title"),
            material: f("material"),
            project_type: f("type"),
        },
    };
    Effect::Call(action)
}

/// The path typed in `U`: `~` expanded, and a relative path taken from the
/// order's project directory (not from where gig tui was started). The
/// confirmation shows the absolute path either way.
fn resolve_artifact_path(ui: &UiState, slug: &str, typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        return String::new();
    }
    let path = upload::expand_home(typed);
    if path.is_absolute() {
        return path.display().to_string();
    }
    let dev = ui
        .data
        .orders
        .iter()
        .find(|r| r.order.slug == slug)
        .and_then(|r| r.order.dev_path.as_deref());
    match dev {
        Some(dev) => std::path::Path::new(dev).join(path).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Text back from $EDITOR for field `index` of the docked form.
pub fn set_edited_field(ui: &mut UiState, index: usize, text: &str) {
    if let Some(form) = ui.form.as_mut() {
        form.set_text(index, text);
    }
}

/// Current text of field `index` of the docked form, for $EDITOR.
pub fn field_text(ui: &UiState, index: usize) -> String {
    ui.form
        .as_ref()
        .and_then(|f| f.fields.get(index))
        .map_or_else(String::new, Field::value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Done(String),
    // Boxed: a dialog is ten times the size of a result line.
    Dialog(Box<Dialog>),
    Created(Box<Created>),
}

// What `/new` scaffolded: a result line, then the new order's Detail with
// the files (TUI-SPEC section 5), since a list of paths is something to
// read rather than a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub order_id: i64,
    pub slug: String,
    // Relative to the project directory when inside it.
    pub files: Vec<String>,
    pub warnings: Vec<String>,
}

impl Created {
    pub fn from_core(c: &orders::OrderCreated) -> Self {
        let dev = c.order.dev_path.as_deref().map(std::path::Path::new);
        let files = c
            .created_files
            .iter()
            .map(|f| {
                dev.and_then(|d| f.strip_prefix(d).ok())
                    .unwrap_or(f)
                    .display()
                    .to_string()
            })
            .collect();
        Self {
            order_id: c.order.id,
            slug: c.order.slug.clone(),
            files,
            warnings: c.warnings.clone(),
        }
    }

    // The next step first, so a cut line keeps it; Detail lists every
    // file.
    pub fn result_line(&self) -> ResultLine {
        let mut text = format!("registered {} \u{b7} next step: grill", self.slug);
        if !self.files.is_empty() {
            text.push_str(&format!(" \u{b7} created {}", self.files.join(", ")));
        }
        for w in &self.warnings {
            text.push_str(&format!(" \u{b7} {w}"));
        }
        if self.warnings.is_empty() {
            ResultLine::done(text)
        } else {
            ResultLine::warning(text)
        }
    }
}

// A parse of one field alone: its refusal can only be about that field.
fn at(field: CoreField) -> impl Fn(Error) -> Error {
    move |e| e.at(field)
}

// gig-core names the input a refusal is about; this is where each form
// shows that input. A field no form edits stays on the result line.
fn label_of(kind: &FormKind, field: CoreField) -> Option<&'static str> {
    use CoreField as F;
    let label = match (kind, field) {
        (FormKind::Paid { .. }, F::Date) => "date",
        (FormKind::Paid { .. }, F::Amount) => "amount",
        (FormKind::Price { .. }, F::Price) => "amount",
        (FormKind::Price { .. } | FormKind::Cancel { .. }, F::Reason) => "reason",
        (FormKind::Change { .. }, F::Description) => "description",
        (FormKind::Change { .. }, F::PriceDelta) => "price delta",
        (FormKind::Note { .. }, F::Note) => "text",
        (FormKind::Scorecard { .. }, F::Decisions) => "decisions",
        (FormKind::Scorecard { .. }, F::RepeatQuestions) => "repeat qs",
        (FormKind::Scorecard { .. }, F::Cleanups) => "cleanups",
        (FormKind::Scorecard { .. }, F::ReportReworks) => "report reworks",
        (FormKind::Scorecard { .. }, F::Score) => "score",
        (FormKind::Artifact { .. }, F::Path) => "path",
        (FormKind::NewOrder | FormKind::NewDraft, F::Slug) => "slug",
        (FormKind::NewOrder | FormKind::NewDraft, F::ProjectType) => "type",
        (FormKind::NewOrder, F::Title) => "title",
        (FormKind::NewOrder, F::Price) => "price",
        _ => return None,
    };
    Some(label)
}

/// Run `action` and show the outcome: a result line, a dialog, or a new
/// order's Detail,
/// or the refusal verbatim as a red result line with the refused form
/// back, as typed, the message under the field it refused. The caller
/// refreshes the snapshot afterwards either way.
// Crate-only so a test cannot run a call without the refresh after it;
// tests go through `App::settle`.
pub(crate) fn perform(ctx: &Ctx, ui: &mut UiState, action: &Action) {
    // Dialogs opened before the upload started can still offer these.
    let lifecycle = match action {
        Action::Start { slug }
        | Action::Paid { slug, .. }
        | Action::Cancel { slug, .. }
        | Action::SentPreview { slug, .. } => Some(slug.as_str()),
        Action::MarkSent(m) => Some(m.slug.as_str()),
        _ => None,
    };
    if let Some(refusal) = upload::busy_with(ui.upload.as_ref(), lifecycle) {
        ui.result = Some(refusal);
        return;
    }
    match run(ctx, action) {
        Ok(Reply::Done(text)) => {
            ui.result = Some(ResultLine::done(text));
            ui.last_form = None;
        }
        Ok(Reply::Created(c)) => {
            ui.result = Some(c.result_line());
            ui.last_form = None;
            ui.show_created(*c);
        }
        Ok(Reply::Dialog(d)) => {
            ui.open_dialog(*d);
            ui.last_form = None;
        }
        Err(e) => {
            ui.result = Some(ResultLine::refusal(&e));
            let Some(mut form) = ui.last_form.take() else {
                return;
            };
            if let Some(label) = e.field().and_then(|f| label_of(&form.kind, f)) {
                form.refuse(label, field_message(&e));
            }
            open(ui, form);
        }
    }
}

fn order_title(ctx: &Ctx, slug: &str) -> Result<String> {
    Ok(repo_orders::resolve(&ctx.conn, slug)?.title)
}

/// The gig-core call behind `action`, with the same arguments the CLI passes.
pub fn run(ctx: &Ctx, action: &Action) -> Result<Reply> {
    match action {
        Action::Start { slug } => {
            let o = orders::start(ctx, Some(slug))?;
            Ok(Reply::Done(format!("started {slug}: now {}", o.status)))
        }
        Action::Paid { slug, date, amount } => {
            let amount = opt_amount(amount).map_err(at(CoreField::Amount))?;
            let o = orders::paid(ctx, Some(slug), non_empty(date), amount, None, None)?;
            let mut parts = vec![format!("{slug} is {}", o.status)];
            if let Some(p) = &o.paid_at {
                parts.push(format!("paid {p}"));
            }
            if let Some(w) = &o.warranty_until {
                parts.push(format!("warranty until {w}"));
            }
            Ok(Reply::Done(parts.join(" \u{b7} ")))
        }
        Action::Price {
            slug,
            amount,
            reason,
        } => {
            let amount = parse_amount(amount).map_err(at(CoreField::Price))?;
            let o = orders::price(ctx, Some(slug), amount, reason.trim())?;
            Ok(Reply::Done(format!(
                "{slug} price is now {}",
                minor_text(o.price_minor)
            )))
        }
        Action::Change {
            slug,
            description,
            delta,
        } => {
            let delta = opt_amount(delta)
                .map_err(at(CoreField::PriceDelta))?
                .unwrap_or(0);
            let shown = orders::change(ctx, Some(slug), description, delta)?;
            Ok(Reply::Done(format!(
                "recorded a requirement change for {slug} \u{b7} price {}",
                minor_text(shown.order.price_minor)
            )))
        }
        Action::Note { slug, text } => {
            orders::note(ctx, Some(slug), text)?;
            Ok(Reply::Done(format!("added a note to {slug}")))
        }
        Action::Scorecard {
            slug,
            decisions,
            repeat_questions,
            cleanups,
            report_reworks,
            score,
            note,
        } => {
            let input = orders::ScorecardInput {
                decisions: count("decisions", decisions).map_err(at(CoreField::Decisions))?,
                repeat_questions: count("repeat_questions", repeat_questions)
                    .map_err(at(CoreField::RepeatQuestions))?,
                cleanups: count("cleanups", cleanups).map_err(at(CoreField::Cleanups))?,
                report_reworks: count("report_reworks", report_reworks)
                    .map_err(at(CoreField::ReportReworks))?,
                score: count("score", score).map_err(at(CoreField::Score))?,
                note: non_empty(note).map(str::to_string),
            };
            orders::scorecard(ctx, Some(slug), &input)?;
            Ok(Reply::Done(format!("saved the scorecard of {slug}")))
        }
        Action::Cancel { slug, reason } => {
            let r = orders::cancel(ctx, Some(slug), reason, true)?;
            Ok(Reply::Done(format!("{slug} is {}", r.order.status)))
        }
        Action::ArchivePreview { slug } => {
            let report = archive::archive(
                ctx,
                Some(slug),
                &archive::ArchiveOptions {
                    yes: false,
                    before_warranty_end: false,
                    no_scorecard: false,
                    purge: false,
                    full: false,
                },
            )?;
            Ok(Reply::Dialog(Box::new(archive_dialog(&report))))
        }
        Action::UploadPreview { slug, package_id } => {
            let dry = packages::upload(
                ctx,
                Some(slug),
                package_id,
                false,
                &DryRunUploader::default(),
            )?;
            let uploaders = offered(&ctx.config.delivery)?;
            let s = Sending {
                slug: slug.clone(),
                title: order_title(ctx, slug)?,
                package_id: package_id.clone(),
                kind: dry.package.kind,
                size: dry.size,
                status: dry.order_status,
                warnings: dry.warnings,
            };
            Ok(Reply::Dialog(Box::new(upload_dialog(&s, &uploaders))))
        }
        Action::SentPreview { slug, package_id } => {
            // The channel is asked next; any hand channel checks the same.
            let dry = packages::sent(ctx, Some(slug), package_id, Channel::Phone, None, false)?;
            let s = Sending {
                slug: slug.clone(),
                title: order_title(ctx, slug)?,
                package_id: package_id.clone(),
                kind: dry.package.kind,
                size: dry.size,
                status: dry.order_status,
                warnings: dry.warnings,
            };
            Ok(Reply::Dialog(Box::new(sent_dialog(&s))))
        }
        Action::MarkSent(m) => {
            let channel = Channel::parse(&m.channel)?;
            let r = packages::sent(
                ctx,
                Some(&m.slug),
                &m.package_id,
                channel,
                non_empty(&m.note),
                true,
            )?;
            Ok(Reply::Done(format!(
                "recorded {} as sent via {channel} \u{b7} order {}",
                m.package_id, r.order_status
            )))
        }
        Action::ArtifactPreview { slug, path } => {
            if path.trim().is_empty() {
                return Err(Error::InvalidInput("path is empty".into()).at(CoreField::Path));
            }
            let file = upload::expand_home(path);
            let dry = artifacts::upload(ctx, Some(slug), &file, false, &DryRunUploader::default())?;
            let uploaders = offered(&ctx.config.delivery)?;
            Ok(Reply::Dialog(Box::new(artifact_dialog(
                slug,
                &order_title(ctx, slug)?,
                &dry.local_path,
                dry.size,
                &uploaders,
            ))))
        }
        Action::NewOrder(n) => {
            let price_minor = opt_amount(&n.price).map_err(at(CoreField::Price))?;
            let project_type =
                ProjectType::parse(&n.project_type).map_err(at(CoreField::ProjectType))?;
            let created = orders::new(
                ctx,
                &orders::NewOrderInput {
                    slug: n.slug.trim(),
                    title: n.title.trim(),
                    price_minor,
                    currency: None,
                    cut_ratio: None,
                    project_type,
                    material_path: non_empty(&n.material),
                    platform: non_empty(&n.platform),
                    external_id: None,
                    client_words: non_empty(&n.client_words),
                    from_draft: n.from_draft,
                    adopt: false,
                    adopt_status: None,
                    no_scaffold: false,
                },
            )?;
            Ok(Reply::Created(Box::new(Created::from_core(&created))))
        }
        Action::NewDraft {
            slug,
            title,
            material,
            project_type,
        } => {
            let project_type = match project_type.trim() {
                "" | NO_TYPE => None,
                t => Some(ProjectType::parse(t).map_err(at(CoreField::ProjectType))?),
            };
            let created = drafts::new(
                ctx,
                slug.trim(),
                non_empty(title),
                non_empty(material),
                project_type,
            )?;
            Ok(Reply::Done(format!(
                "created draft {} \u{b7} notes {}",
                created.draft.slug,
                created.notes_path.display()
            )))
        }
    }
}

impl Action {
    /// Text of the spinner row drawn before a call that can take a while on
    /// the UI thread (hashing a package, walking a project, scaffolding);
    /// `None` for quick database writes.
    pub fn busy_text(&self) -> Option<&'static str> {
        match self {
            Action::UploadPreview { .. } | Action::SentPreview { .. } | Action::MarkSent(_) => {
                Some("checking the package\u{2026}")
            }
            Action::ArtifactPreview { .. } => Some("reading the file\u{2026}"),
            Action::ArchivePreview { .. } => {
                Some("checking the project (dirty files, large files)\u{2026}")
            }
            Action::NewOrder(_) => Some("creating the project directory\u{2026}"),
            Action::NewDraft { .. } => Some("creating the draft\u{2026}"),
            _ => None,
        }
    }
}

fn non_empty(s: &str) -> Option<&str> {
    let t = s.trim();
    (!t.is_empty()).then_some(t)
}

fn opt_amount(s: &str) -> Result<Option<i64>> {
    non_empty(s).map(parse_amount).transpose()
}

fn count(name: &str, s: &str) -> Result<i64> {
    s.trim()
        .parse()
        .map_err(|_| Error::InvalidInput(format!("{name} must be a whole number, got {s:?}")))
}

/// Newest link among the order's packages and artifacts: the short link when
/// there is one, else the full url. A Folder Copy has no link (CONTEXT.md):
/// its record holds the copy's path, which is never copied for one.
pub fn latest_link(row: &OrderRow) -> Option<String> {
    let packages = row
        .packages
        .iter()
        .filter(|p| !folder_package(p))
        .filter_map(|p| {
            let link = p.short_url.clone().or_else(|| p.remote_url.clone())?;
            let at = p.sent_at.clone().unwrap_or_else(|| p.updated_at.clone());
            Some((at, link))
        });
    let artifacts = row
        .artifacts
        .iter()
        .filter(|a| !folder_artifact(a))
        .filter_map(|a| {
            let link = a.short_url.clone().or_else(|| a.remote_url.clone())?;
            Some((a.uploaded_at.clone(), link))
        });
    packages
        .chain(artifacts)
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, link)| link)
}

// A package sent by a Folder Copy: its channel says so, and its uploader
// names the folder.
pub fn folder_package(p: &gig_core::models::Package) -> bool {
    p.channel == Some(Channel::Folder) || is_folder_uploader(p.uploader.as_deref())
}

// An artifact has no channel; only its uploader tells a Folder Copy.
pub fn folder_artifact(a: &gig_core::models::Artifact) -> bool {
    is_folder_uploader(a.uploader.as_deref())
}

fn is_folder_uploader(name: Option<&str>) -> bool {
    name.is_some_and(|n| matches!(UploaderName::parse(n), Ok(UploaderName::Folder(_))))
}

// The link a package or artifact gives the client: the Short Link, else
// the URL (a Pan Share's carries its code).
pub fn package_link(p: &gig_core::models::Package) -> Option<&str> {
    if folder_package(p) {
        return None;
    }
    p.short_url.as_deref().or(p.remote_url.as_deref())
}

pub fn artifact_link(a: &gig_core::models::Artifact) -> Option<&str> {
    if folder_artifact(a) {
        return None;
    }
    a.short_url.as_deref().or(a.remote_url.as_deref())
}

fn minor_text(m: Option<i64>) -> String {
    m.map(format_minor).unwrap_or_default()
}

pub fn paid_form(row: &OrderRow, today: &str) -> Form {
    let o = &row.order;
    Form::new(
        format!("Record payment \u{b7} {}", o.slug),
        FormKind::Paid {
            slug: o.slug.clone(),
        },
        vec![
            Field::text("date", today),
            Field::text("amount", minor_text(o.price_minor)),
        ],
    )
}

pub fn price_form(row: &OrderRow) -> Form {
    let o = &row.order;
    Form::new(
        format!("Change the price \u{b7} {}", o.slug),
        FormKind::Price {
            slug: o.slug.clone(),
        },
        vec![
            Field::text("amount", minor_text(o.price_minor)),
            Field::text("reason", ""),
        ],
    )
}

pub fn change_form(row: &OrderRow) -> Form {
    let o = &row.order;
    Form::new(
        format!("Requirement change \u{b7} {}", o.slug),
        FormKind::Change {
            slug: o.slug.clone(),
        },
        vec![
            Field::lines("description", ""),
            Field::text("price delta", "0"),
        ],
    )
}

pub fn note_form(row: &OrderRow) -> Form {
    let o = &row.order;
    Form::new(
        format!("Add a note \u{b7} {}", o.slug),
        FormKind::Note {
            slug: o.slug.clone(),
        },
        vec![Field::lines("text", "")],
    )
}

pub fn scorecard_form(row: &OrderRow) -> Form {
    let o = &row.order;
    let s = row.scorecard.as_ref();
    let n = |v: Option<i64>| v.unwrap_or(0).to_string();
    let score = s.and_then(|s| s.score).unwrap_or(3).to_string();
    Form::new(
        format!("Scorecard \u{b7} {}", o.slug),
        FormKind::Scorecard {
            slug: o.slug.clone(),
        },
        vec![
            Field::text("decisions", n(s.and_then(|s| s.decisions))),
            Field::text("repeat qs", n(s.and_then(|s| s.repeat_questions))),
            Field::text("cleanups", n(s.and_then(|s| s.cleanups))),
            Field::text("report reworks", n(s.and_then(|s| s.report_reworks))),
            Field::select("score", &["1", "2", "3", "4", "5"], &score),
            Field::text("note", s.and_then(|s| s.note.clone()).unwrap_or_default()),
        ],
    )
}

pub fn cancel_form(row: &OrderRow) -> Form {
    let o = &row.order;
    Form::new(
        format!("Cancel order \u{b7} {}", o.slug),
        FormKind::Cancel {
            slug: o.slug.clone(),
        },
        vec![Field::text("reason", "")],
    )
}

// An empty note records none, so the note costs one Enter when there is
// nothing to say.
pub fn sent_note_form(slug: &str, package_id: &str, channel: &str) -> Form {
    Form::new(
        format!("Sent by {channel} \u{b7} {package_id}"),
        FormKind::SentNote {
            slug: slug.to_string(),
            package_id: package_id.to_string(),
            channel: channel.to_string(),
        },
        vec![Field::text("note", "")],
    )
}

/// `U`: one typed path; `~/` is expanded.
pub fn artifact_form(slug: &str) -> Form {
    Form::new(
        format!("Upload an artifact \u{b7} {slug}"),
        FormKind::Artifact {
            slug: slug.to_string(),
        },
        vec![Field::text("path", "")],
    )
}

/// `N`, or `P` on a draft: `from_draft` on and the slug fixed.
pub fn new_order_form(draft: Option<&Draft>) -> Form {
    let types = project_types();
    let ty = draft
        .and_then(|d| d.project_type)
        .map_or("custom", |t| t.as_str());
    let slug = Field::text("slug", draft.map_or("", |d| d.slug.as_str()));
    let from_draft = Field::toggle("from draft", draft.is_some());
    let (slug, from_draft) = if draft.is_some() {
        (slug.locked(), from_draft.locked())
    } else {
        (slug, from_draft)
    };
    let title = match draft {
        Some(d) => format!("Promote quote draft \u{b7} {}", d.slug),
        None => "New order".to_string(),
    };
    Form::new(
        title,
        FormKind::NewOrder,
        vec![
            slug,
            Field::text(
                "title",
                draft.and_then(|d| d.title.clone()).unwrap_or_default(),
            ),
            Field::text("price", ""),
            Field::select("type", &types, ty),
            Field::text(
                "material",
                draft
                    .and_then(|d| d.material_path.clone())
                    .unwrap_or_default(),
            ),
            Field::text("platform", ""),
            Field::lines("client words", ""),
            from_draft,
        ],
    )
}

pub fn new_draft_form() -> Form {
    let mut types = vec![NO_TYPE];
    types.extend(project_types());
    Form::new(
        "New quote draft",
        FormKind::NewDraft,
        vec![
            Field::text("slug", ""),
            Field::text("title", ""),
            Field::text("material", ""),
            Field::select("type", &types, NO_TYPE),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_uploader_on_offer_is_refused_with_gig_cores_message() {
        let e = require_uploader("", Vec::new()).unwrap_err();
        assert_eq!(e.code(), "config");
        assert!(e.to_string().contains("no uploader is set"), "{e}");
        let some = require_uploader("", vec!["s3:a".into()]).unwrap();
        assert_eq!(some, ["s3:a"]);
    }

    // Every form, so a label renamed in a builder cannot leave a gig-core
    // refusal with nowhere to go.
    #[test]
    fn each_mapped_field_is_a_field_of_its_form() {
        use CoreField as F;
        let snap = crate::data::tests::sample_snapshot("2026-09-29");
        let r = &snap.orders[0];
        let draft = crate::data::tests::draft(1, "d", "2026-09-01T00:00:00Z");
        let forms = [
            paid_form(r, "2026-09-29"),
            price_form(r),
            change_form(r),
            note_form(r),
            scorecard_form(r),
            cancel_form(r),
            sent_note_form(&r.order.slug, "v1", "phone"),
            artifact_form(&r.order.slug),
            new_order_form(None),
            new_order_form(Some(&draft)),
            new_draft_form(),
        ];
        let all = [
            F::Slug,
            F::Title,
            F::ProjectType,
            F::Price,
            F::Amount,
            F::Date,
            F::Reason,
            F::Description,
            F::PriceDelta,
            F::Note,
            F::Decisions,
            F::RepeatQuestions,
            F::Cleanups,
            F::ReportReworks,
            F::Score,
            F::Path,
        ];
        let mut placed = Vec::new();
        for form in &forms {
            for field in all {
                let Some(label) = label_of(&form.kind, field) else {
                    continue;
                };
                assert!(form.field(label).is_some(), "{:?} {field:?}", form.kind);
                placed.push(field);
            }
        }
        // Each field gig-core names has a place in some form.
        for field in all {
            assert!(placed.contains(&field), "{field:?}");
        }
    }

    #[test]
    fn folder_uploaders_copy_the_others_upload() {
        assert_eq!(uploader_choice("folder:vm"), "Copy into folder:vm");
        assert_eq!(uploader_choice("s3:r2"), "Upload with s3:r2");
        assert_eq!(uploader_choice("baidupcs"), "Upload with baidupcs");
    }
}
