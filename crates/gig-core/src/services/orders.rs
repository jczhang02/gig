use crate::context;
use crate::models::{
    Artifact, Event, Order, OrderStatus, Package, PriceHistory, ProjectType, RequirementChange,
    Scorecard,
};
use crate::money::format_minor;
use crate::repo::{
    self, artifacts, drafts as draft_repo, events, orders as repo_orders, packages, scorecards,
};
use crate::services::{drafts, require_yes, scaffold, validate_slug, Ctx};
use crate::{clock, Error, Field, Result};
use serde::Serialize;
use std::path::PathBuf;

pub struct NewOrderInput<'a> {
    pub slug: &'a str,
    pub title: &'a str,
    pub price_minor: Option<i64>,
    pub currency: Option<&'a str>,
    pub cut_ratio: Option<f64>,
    // The first is the order's type; AGENTS.md also carries each further
    // type's own section (`templates::render_agents`).
    pub project_types: &'a [ProjectType],
    pub material_path: Option<&'a str>,
    pub platform: Option<&'a str>,
    pub external_id: Option<&'a str>,
    pub client_words: Option<&'a str>,
    pub from_draft: bool,
    pub adopt: bool,
    pub adopt_status: Option<OrderStatus>,
    pub no_scaffold: bool,
}

#[derive(Debug, Serialize)]
pub struct OrderCreated {
    pub order: Order,
    pub created_files: Vec<PathBuf>,
    pub moved_files: Vec<PathBuf>,
    pub warnings: Vec<String>,
    pub next_action: String,
}

pub fn new(ctx: &Ctx, input: &NewOrderInput<'_>) -> Result<OrderCreated> {
    validate_slug(input.slug)?;
    if input.title.trim().is_empty() {
        return Err(Error::InvalidInput("title is empty".into()).at(Field::Title));
    }
    if let Some(r) = input.cut_ratio {
        if !(0.0..=1.0).contains(&r) {
            return Err(Error::InvalidInput(
                "cut ratio must be between 0 and 1".into(),
            ));
        }
    }
    if input.price_minor.is_some_and(|p| p < 0) {
        return Err(Error::InvalidInput("price must not be negative".into()).at(Field::Price));
    }
    let Some(&project_type) = input.project_types.first() else {
        return Err(Error::InvalidInput("no project type given".into()).at(Field::ProjectType));
    };
    if let Some(t) = repeated(input.project_types) {
        return Err(
            Error::InvalidInput(format!("project type {t} is given twice")).at(Field::ProjectType),
        );
    }
    let dev_path = ctx.config.general.dev_root.join(input.slug);
    let exists = dev_path.exists();
    if exists && !input.adopt {
        return Err(Error::InvalidInput(format!(
            "{} already exists; pass --adopt to register it as is",
            dev_path.display()
        ))
        .at(Field::Slug));
    }
    if input.adopt && !exists {
        return Err(Error::NotFound(format!(
            "--adopt needs an existing directory at {}",
            dev_path.display()
        )));
    }
    if input.adopt_status.is_some() && !input.adopt {
        return Err(Error::InvalidInput(
            "--status is only valid with --adopt".into(),
        ));
    }
    let draft = if input.from_draft {
        // The draft is named by the order's slug.
        Some(drafts::open_draft(ctx, input.slug).map_err(|e| e.at(Field::Slug))?)
    } else {
        None
    };
    let draft_notes = draft.as_ref().and_then(drafts::read_notes);
    let promotion = draft
        .as_ref()
        .map(|d| drafts::plan_promotion(d, &dev_path))
        .transpose()?;

    let now = clock::now();
    let status = input.adopt_status.unwrap_or(OrderStatus::Queued);
    let material = input
        .material_path
        .map(str::to_string)
        .or_else(|| draft.as_ref().and_then(|d| d.material_path.clone()));
    let started = matches!(
        status,
        OrderStatus::InProgress | OrderStatus::Delivered | OrderStatus::Paid
    );
    let order = repo_orders::insert(
        &ctx.conn,
        &repo_orders::NewOrder {
            id: None,
            slug: input.slug,
            title: input.title,
            material_path: material.as_deref(),
            platform: input.platform,
            external_id: input.external_id,
            project_type,
            status,
            currency: input
                .currency
                .unwrap_or(&ctx.config.general.default_currency),
            price_minor: input.price_minor,
            cut_ratio: input
                .cut_ratio
                .unwrap_or(ctx.config.general.default_cut_ratio),
            dev_path: Some(&dev_path.to_string_lossy()),
            archive_path: None,
            client_words: input.client_words,
            notes: "",
            created_at: &now,
            started_at: started.then_some(now.as_str()),
            delivered_at: None,
            paid_at: None,
            received_at: None,
            warranty_until: None,
            archived_at: None,
            cancelled_at: None,
            cancel_reason: None,
            legacy_id: None,
        },
    )?;

    let mut created_files = Vec::new();
    let mut warnings = Vec::new();
    if input.cut_ratio.is_none() {
        warnings.push(format!(
            "cut ratio not given: recorded the default {}; QUOTE.md marks it (to fill) until JC states it",
            order.cut_ratio
        ));
    }
    // The database keeps one type, so a further type no AGENTS.md carries
    // would otherwise vanish without a word.
    let further: Vec<&str> = input.project_types[1..]
        .iter()
        .map(|t| t.as_str())
        .collect();
    let unscaffolded = if input.adopt {
        Some("--adopt")
    } else {
        input.no_scaffold.then_some("--no-scaffold")
    };
    if let Some(flag) = unscaffolded.filter(|_| !further.is_empty()) {
        warnings.push(format!(
            "{flag} writes no AGENTS.md: the order records {project_type}; {} is written nowhere",
            further.join(", ")
        ));
    }
    if input.adopt {
        warnings.extend(scaffold::adoption_warnings(&dev_path));
        repo_orders::append_note(&ctx.conn, order.id, &now, "adopted existing directory")?;
    } else if !input.no_scaffold {
        match scaffold::create(
            &ctx.config,
            &order,
            input.project_types,
            draft_notes.as_deref(),
            input.cut_ratio.is_some(),
        ) {
            Ok(s) => {
                created_files = s.created;
                warnings.extend(s.warnings);
            }
            Err(e) => {
                repo_orders::delete(&ctx.conn, order.id)?;
                return Err(e);
            }
        }
    }
    let mut moved_files = Vec::new();
    if let (Some(d), Some(plan)) = (&draft, &promotion) {
        let (_, moved) = drafts::promote(ctx, d, order.id, plan)?;
        if !moved.is_empty() {
            warnings.push(format!(
                "draft samples moved into {}: {} file(s); NOTES.md is embedded in .gig/JOB.md",
                dev_path.join(drafts::SAMPLES_DIR).display(),
                moved.len()
            ));
        }
        moved_files = moved;
    }
    let order = repo_orders::find_by_id(&ctx.conn, order.id)?;
    let next_action = order.next_action(&clock::today());
    Ok(OrderCreated {
        order,
        created_files,
        moved_files,
        warnings,
        next_action,
    })
}

fn repeated(types: &[ProjectType]) -> Option<ProjectType> {
    types
        .iter()
        .enumerate()
        .find(|(i, t)| types[..*i].contains(t))
        .map(|(_, t)| *t)
}

#[derive(Debug, Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub order: Order,
    pub next_action: String,
    pub days_in_status: Option<i64>,
    pub unpaid: bool,
    pub awaiting_payout: bool,
}

pub fn list(ctx: &Ctx, all: bool) -> Result<Vec<Listed>> {
    let zone = clock::Zone::local();
    let today = zone.today();
    // Archived orders still awaiting the platform payout stay in the default view.
    repo_orders::list(&ctx.conn, true)?
        .into_iter()
        .filter(|o| all || o.status.is_active() || o.awaiting_payout())
        .map(|o| {
            let revised = events::last_at(&ctx.conn, o.id, events::REVISION_STARTED)?;
            Ok(Listed {
                next_action: o.next_action(&today),
                days_in_status: o.days_in_status(revised.as_deref(), &today, &zone),
                unpaid: matches!(o.status, OrderStatus::Delivered),
                awaiting_payout: o.awaiting_payout(),
                order: o,
            })
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct Shown {
    pub order: Order,
    pub next_action: String,
    pub awaiting_payout: bool,
    pub paths: ShownPaths,
    pub packages: Vec<Package>,
    pub artifacts: Vec<Artifact>,
    pub requirement_changes: Vec<RequirementChange>,
    pub price_history: Vec<PriceHistory>,
    pub events: Vec<Event>,
    pub scorecard: Option<Scorecard>,
}

#[derive(Debug, Serialize)]
pub struct ShownPaths {
    pub dev_path: Option<String>,
    pub archive_path: Option<String>,
    pub job_md: Option<String>,
    pub quote_md: Option<String>,
    pub delivery_dir: Option<String>,
}

pub fn show(ctx: &Ctx, key: Option<&str>) -> Result<Shown> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let root = order
        .archive_path
        .clone()
        .filter(|_| order.status == OrderStatus::Archived)
        .or_else(|| order.dev_path.clone())
        .map(PathBuf::from);
    let sub = |s: &str| {
        root.as_ref()
            .map(|r| r.join(s).to_string_lossy().into_owned())
    };
    Ok(Shown {
        next_action: order.next_action(&clock::today()),
        awaiting_payout: order.awaiting_payout(),
        paths: ShownPaths {
            dev_path: order.dev_path.clone(),
            archive_path: order.archive_path.clone(),
            job_md: sub(".gig/JOB.md"),
            quote_md: sub(".gig/QUOTE.md"),
            delivery_dir: sub("delivery"),
        },
        packages: packages::list_for_order(&ctx.conn, order.id)?,
        artifacts: artifacts::list_for_order(&ctx.conn, order.id)?,
        requirement_changes: repo::list_requirement_changes(&ctx.conn, order.id)?,
        price_history: repo::list_price_history(&ctx.conn, order.id)?,
        events: events::list_for_order(&ctx.conn, order.id)?,
        scorecard: scorecards::find(&ctx.conn, order.id)?,
        order,
    })
}

pub fn start(ctx: &Ctx, key: Option<&str>) -> Result<Order> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let now = clock::now();
    match o.status {
        OrderStatus::Queued => {
            repo_orders::set_text(&ctx.conn, o.id, "started_at", Some(&now))?;
        }
        OrderStatus::Delivered => {
            repo_orders::append_note(&ctx.conn, o.id, &now, "revision started")?;
            events::insert(&ctx.conn, o.id, events::REVISION_STARTED, None, &now)?;
        }
        other => {
            return Err(Error::InvalidState(format!(
                "cannot start from {other}; start needs queued or delivered"
            )))
        }
    }
    repo_orders::set_status(&ctx.conn, o.id, OrderStatus::InProgress)?;
    repo_orders::find_by_id(&ctx.conn, o.id)
}

pub fn change(
    ctx: &Ctx,
    key: Option<&str>,
    description: &str,
    price_delta_minor: i64,
) -> Result<Shown> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if !o.status.is_active() {
        return Err(Error::InvalidState(format!("order is {}", o.status)));
    }
    if description.trim().is_empty() {
        return Err(Error::InvalidInput("description is empty".into()).at(Field::Description));
    }
    let new = match (o.price_minor, price_delta_minor) {
        (_, 0) => o.price_minor,
        // A delta on no price would make the delta itself the price.
        (None, _) => {
            return Err(Error::InvalidInput(format!(
                "{} has no price to change; set one with gig price first",
                o.slug
            ))
            .at(Field::PriceDelta))
        }
        (Some(p), d) => Some(p + d),
    };
    // The delta is the input that took the price below zero.
    if new.is_some_and(|p| p < 0) {
        return Err(Error::InvalidInput("price must not be negative".into()).at(Field::PriceDelta));
    }
    let now = clock::now();
    repo::insert_requirement_change(&ctx.conn, o.id, description.trim(), price_delta_minor, &now)?;
    if let Some(new) = new.filter(|_| price_delta_minor != 0) {
        repo::insert_price_history(
            &ctx.conn,
            o.id,
            o.price_minor,
            Some(new),
            Some(&format!("requirement change: {}", description.trim())),
            &now,
        )?;
        repo_orders::set_price(&ctx.conn, o.id, Some(new))?;
    }
    show(ctx, Some(&o.slug))
}

pub fn price(ctx: &Ctx, key: Option<&str>, new_minor: i64, reason: &str) -> Result<Order> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if new_minor < 0 {
        return Err(Error::InvalidInput("price must not be negative".into()).at(Field::Price));
    }
    if reason.trim().is_empty() {
        return Err(Error::InvalidInput("reason is empty".into()).at(Field::Reason));
    }
    let now = clock::now();
    repo::insert_price_history(
        &ctx.conn,
        o.id,
        o.price_minor,
        Some(new_minor),
        Some(reason.trim()),
        &now,
    )?;
    repo_orders::set_price(&ctx.conn, o.id, Some(new_minor))?;
    repo_orders::find_by_id(&ctx.conn, o.id)
}

pub fn note(ctx: &Ctx, key: Option<&str>, text: &str) -> Result<Order> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if text.trim().is_empty() {
        return Err(Error::InvalidInput("note is empty".into()).at(Field::Note));
    }
    repo_orders::append_note(&ctx.conn, o.id, &clock::now(), text)?;
    repo_orders::find_by_id(&ctx.conn, o.id)
}

// The platform pays JC out after the client confirms the settlement, so
// `received` may come later, on a paid or archived order. With neither
// `warranty_start` nor `received`, a paid order has nothing to change.
pub fn paid(
    ctx: &Ctx,
    key: Option<&str>,
    date: Option<&str>,
    amount_minor: Option<i64>,
    warranty_start: Option<&str>,
    received: Option<&str>,
) -> Result<Order> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    for d in [warranty_start, received].into_iter().flatten() {
        clock::parse_date(d)?;
    }
    if amount_minor.is_some_and(|a| a < 0) {
        return Err(Error::InvalidInput("amount must not be negative".into()).at(Field::Amount));
    }
    let days = ctx.config.general.warranty_days;
    let now = clock::now();
    match o.status {
        OrderStatus::Delivered => {
            let date = match date {
                Some(d) => {
                    clock::parse_date(d).map_err(|e| e.at(Field::Date))?;
                    d.to_string()
                }
                None => clock::today(),
            };
            if let Some(a) = amount_minor {
                if Some(a) != o.price_minor {
                    repo::insert_price_history(
                        &ctx.conn,
                        o.id,
                        o.price_minor,
                        Some(a),
                        Some("final amount paid"),
                        &now,
                    )?;
                    repo_orders::set_price(&ctx.conn, o.id, Some(a))?;
                }
            }
            let until = clock::date_plus_days(warranty_start.unwrap_or(&date), days)?;
            repo_orders::set_text(&ctx.conn, o.id, "paid_at", Some(&date))?;
            repo_orders::set_text(&ctx.conn, o.id, "warranty_until", Some(&until))?;
            repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Paid)?;
            if let Some(w) = warranty_start {
                events::insert(&ctx.conn, o.id, events::WARRANTY_START, Some(w), &now)?;
            }
            if let Some(r) = received {
                record_payout(ctx, &o, r, &now)?;
            }
        }
        OrderStatus::Paid | OrderStatus::Archived => {
            if warranty_start.is_none() && received.is_none() {
                return Err(Error::InvalidState(format!(
                    "order is already {}; pass --received or --warranty-start",
                    o.status
                )));
            }
            if date.is_some() || amount_minor.is_some() {
                return Err(Error::InvalidInput(
                    "on a paid order --date and --amount cannot change; use --received for the payout date"
                        .into(),
                ));
            }
            if warranty_start.is_some() && o.status == OrderStatus::Archived {
                return Err(Error::InvalidState(
                    "the warranty of an archived order cannot move".into(),
                ));
            }
            if received.is_some() && o.paid_at.is_none() {
                return Err(Error::InvalidState(format!(
                    "order was never paid; {} has no payout to record",
                    o.slug
                )));
            }
            if received.is_some() && o.received_at.is_some() {
                return Err(Error::InvalidState("payout is already recorded".into()));
            }
            if let Some(w) = warranty_start {
                let until = clock::date_plus_days(w, days)?;
                repo_orders::set_text(&ctx.conn, o.id, "warranty_until", Some(&until))?;
                events::insert(&ctx.conn, o.id, events::WARRANTY_START, Some(w), &now)?;
            }
            if let Some(r) = received {
                record_payout(ctx, &o, r, &now)?;
            }
        }
        s => {
            return Err(Error::InvalidState(format!(
                "paid needs delivered, order is {s}"
            )))
        }
    }
    repo_orders::find_by_id(&ctx.conn, o.id)
}

fn record_payout(ctx: &Ctx, o: &Order, date: &str, now: &str) -> Result<()> {
    repo_orders::set_text(&ctx.conn, o.id, "received_at", Some(date))?;
    events::insert(&ctx.conn, o.id, events::PAYOUT_RECEIVED, Some(date), now)?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct CancelResult {
    pub order: Order,
    pub dry_run: bool,
}

pub fn cancel(ctx: &Ctx, key: Option<&str>, reason: &str, yes: bool) -> Result<CancelResult> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if !matches!(o.status, OrderStatus::Queued | OrderStatus::InProgress) {
        return Err(Error::InvalidState(format!(
            "cancel needs queued or in_progress, order is {}",
            o.status
        )));
    }
    if reason.trim().is_empty() {
        return Err(Error::InvalidInput("reason is empty".into()).at(Field::Reason));
    }
    if !yes {
        return Ok(CancelResult {
            order: o,
            dry_run: true,
        });
    }
    require_yes(yes, "cancel order")?;
    let now = clock::now();
    repo_orders::set_text(&ctx.conn, o.id, "cancelled_at", Some(&now))?;
    repo_orders::set_text(&ctx.conn, o.id, "cancel_reason", Some(reason.trim()))?;
    repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Cancelled)?;
    Ok(CancelResult {
        order: repo_orders::find_by_id(&ctx.conn, o.id)?,
        dry_run: false,
    })
}

pub struct ScorecardInput {
    pub decisions: i64,
    pub repeat_questions: i64,
    pub cleanups: i64,
    pub report_reworks: i64,
    pub score: i64,
    pub note: Option<String>,
}

pub fn scorecard(ctx: &Ctx, key: Option<&str>, input: &ScorecardInput) -> Result<Scorecard> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if !(1..=5).contains(&input.score) {
        return Err(Error::InvalidInput("score must be 1..5".into()).at(Field::Score));
    }
    for (name, v, field) in [
        ("decisions", input.decisions, Field::Decisions),
        (
            "repeat_questions",
            input.repeat_questions,
            Field::RepeatQuestions,
        ),
        ("cleanups", input.cleanups, Field::Cleanups),
        ("report_reworks", input.report_reworks, Field::ReportReworks),
    ] {
        if v < 0 {
            return Err(Error::InvalidInput(format!("{name} must not be negative")).at(field));
        }
    }
    let days_to_preview = match (
        &o.started_at,
        events::first_at(&ctx.conn, o.id, events::PREVIEW_SENT)?,
    ) {
        (Some(start), Some(preview)) => Some(clock::days_between(start, &preview)?),
        _ => None,
    };
    scorecards::upsert(
        &ctx.conn,
        &Scorecard {
            order_id: o.id,
            decisions: Some(input.decisions),
            repeat_questions: Some(input.repeat_questions),
            days_to_preview,
            cleanups: Some(input.cleanups),
            check_rejections: Some(events::count(&ctx.conn, o.id, events::CHECK_REJECTED)?),
            report_reworks: Some(input.report_reworks),
            score: Some(input.score),
            note: input.note.clone(),
            created_at: clock::now(),
        },
    )
}

pub fn cd(ctx: &Ctx, key: Option<&str>) -> Result<String> {
    let o = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let p = if o.status == OrderStatus::Archived {
        o.archive_path.or(o.dev_path)
    } else {
        o.dev_path.or(o.archive_path)
    };
    p.ok_or_else(|| Error::NotFound("order has no directory".into()))
}

#[derive(Debug, Serialize)]
pub struct Deleted {
    pub order: Order,
    pub would_delete: &'static str,
    pub dry_run: bool,
}

pub fn delete(ctx: &Ctx, slug: &str, yes: bool) -> Result<Deleted> {
    let o = repo_orders::resolve(&ctx.conn, slug)?;
    if !yes {
        return Ok(Deleted {
            order: o,
            would_delete: "order row",
            dry_run: true,
        });
    }
    if let Some(d) = draft_repo::list(&ctx.conn, true)?
        .into_iter()
        .find(|d| d.promoted_order_id == Some(o.id))
    {
        draft_repo::close(
            &ctx.conn,
            d.id,
            d.status,
            d.drop_reason.as_deref(),
            d.notes_snapshot.as_deref(),
            None,
            &clock::now(),
        )?;
    }
    repo_orders::delete(&ctx.conn, o.id)?;
    Ok(Deleted {
        order: o,
        would_delete: "order row",
        dry_run: false,
    })
}

pub fn describe_price(o: &Order) -> String {
    match o.price_minor {
        Some(p) => format!("{} {}", o.currency, format_minor(p)),
        None => "no price".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn make(ctx: &Ctx, slug: &str) -> Order {
        new(
            ctx,
            &NewOrderInput {
                slug,
                title: "Test",
                price_minor: Some(80000),
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool],
                material_path: Some("/mnt/x"),
                platform: None,
                external_id: None,
                client_words: Some("go"),
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: false,
            },
        )
        .unwrap()
        .order
    }

    #[test]
    fn new_scaffolds_and_registers() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let created = new(
            &ctx,
            &NewOrderInput {
                slug: "tk",
                title: "TK",
                price_minor: Some(80000),
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool],
                material_path: Some("/mnt/092902"),
                platform: Some("platform-a"),
                external_id: None,
                client_words: Some("报价 800"),
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: false,
            },
        )
        .unwrap();
        let dev = root.path().join("dev/tk");
        assert!(dev.join(".gig/JOB.md").is_file());
        assert!(dev.join(".gig/QUOTE.md").is_file());
        assert!(dev.join(".gitignore").is_file());
        assert!(std::fs::read_to_string(dev.join(".gig/QUOTE.md"))
            .unwrap()
            .contains("CNY 800.00"));
        // No --cut-ratio: the default is recorded but QUOTE.md does not state it as JC's.
        assert!(std::fs::read_to_string(dev.join(".gig/QUOTE.md"))
            .unwrap()
            .contains("- cut: (to fill; default 0.6)"));
        assert!(
            created.warnings.iter().any(|w| w.contains("cut ratio")),
            "{:?}",
            created.warnings
        );
        assert_eq!(created.order.status, OrderStatus::Queued);
        assert_eq!(created.next_action, "start");
        assert_eq!(created.order.price.as_deref(), Some("800.00"));
        // second time: refuse without adopt
        assert!(make_result(&ctx, "tk").is_err());
        assert!(dev.join(".git").exists() || created.warnings.iter().any(|w| w.contains("git")));
    }

    #[test]
    fn scaffold_renders_the_optional_gitattributes_template() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        make(&ctx, "plain");
        assert!(!root.path().join("dev/plain/.gitattributes").exists());
        std::fs::write(
            ctx.config.general.templates_dir.join("gitattributes"),
            ".gig export-ignore\n",
        )
        .unwrap();
        make(&ctx, "attrs");
        assert_eq!(
            std::fs::read_to_string(root.path().join("dev/attrs/.gitattributes")).unwrap(),
            ".gig export-ignore\n"
        );
    }

    fn make_result(ctx: &Ctx, slug: &str) -> Result<OrderCreated> {
        new(
            ctx,
            &NewOrderInput {
                slug,
                title: "T",
                price_minor: None,
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Custom],
                material_path: None,
                platform: None,
                external_id: None,
                client_words: None,
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: false,
            },
        )
    }

    #[test]
    fn adopt_existing_directory() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let dev = root.path().join("dev/old");
        std::fs::create_dir_all(dev.join(".gig")).unwrap();
        std::fs::write(dev.join(".gig/JOB.md"), "x").unwrap();
        let created = new(
            &ctx,
            &NewOrderInput {
                slug: "old",
                title: "Old",
                price_minor: Some(80000),
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool],
                material_path: None,
                platform: None,
                external_id: None,
                client_words: None,
                from_draft: false,
                adopt: true,
                adopt_status: Some(OrderStatus::InProgress),
                no_scaffold: false,
            },
        )
        .unwrap();
        assert_eq!(created.order.status, OrderStatus::InProgress);
        assert!(created.order.started_at.is_some());
        assert!(created.created_files.is_empty());
        assert!(created.warnings.iter().any(|w| w.contains("QUOTE.md")));
        assert_eq!(
            std::fs::read_to_string(dev.join(".gig/JOB.md")).unwrap(),
            "x"
        );
    }

    #[test]
    fn from_draft_promotes_and_embeds_notes() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let d = drafts::new(&ctx, "job1", Some("J"), Some("/mnt/1"), None).unwrap();
        std::fs::write(&d.notes_path, "客户预算 800\n").unwrap();
        let created = new(
            &ctx,
            &NewOrderInput {
                slug: "job1",
                title: "Job 1",
                price_minor: Some(80000),
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool],
                material_path: None,
                platform: None,
                external_id: None,
                client_words: None,
                from_draft: true,
                adopt: false,
                adopt_status: None,
                no_scaffold: false,
            },
        )
        .unwrap();
        assert_eq!(created.order.material_path.as_deref(), Some("/mnt/1"));
        let job = std::fs::read_to_string(root.path().join("dev/job1/.gig/JOB.md")).unwrap();
        assert!(job.contains("客户预算 800"));
        assert!(!d.notes_path.exists());
        let drafts = draft_repo::list(&ctx.conn, true).unwrap();
        assert_eq!(drafts[0].promoted_order_id, Some(created.order.id));
    }

    fn typed_templates(ctx: &Ctx) {
        let t = &ctx.config.general.templates_dir;
        std::fs::write(
            t.join("AGENTS.tool.md.j2"),
            "# A\n\n## Tool projects\n\n- t\n\n## Project-specific\n\n- p\n",
        )
        .unwrap();
        std::fs::write(
            t.join("AGENTS.cv_ml.md.j2"),
            "# A\n\n## CV / ML projects\n\n- c\n\n## Project-specific\n\n- q\n",
        )
        .unwrap();
    }

    fn plain_input(slug: &str) -> NewOrderInput<'_> {
        NewOrderInput {
            from_draft: false,
            ..from_draft_input(slug)
        }
    }

    #[test]
    fn several_types_record_the_first_and_render_each_section() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        typed_templates(&ctx);
        let created = new(
            &ctx,
            &NewOrderInput {
                project_types: &[ProjectType::Tool, ProjectType::CvMl],
                ..plain_input("mixed")
            },
        )
        .unwrap();
        assert_eq!(created.order.project_type, ProjectType::Tool);
        assert_eq!(
            repo_orders::find_by_id(&ctx.conn, created.order.id)
                .unwrap()
                .project_type,
            ProjectType::Tool
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("dev/mixed/AGENTS.md")).unwrap(),
            "# A\n\n## Tool projects\n\n- t\n\n## CV / ML projects\n\n- c\n\n## Project-specific\n\n- p\n"
        );
        assert!(!created.warnings.iter().any(|w| w.contains("AGENTS")));

        let generic = new(
            &ctx,
            &NewOrderInput {
                project_types: &[ProjectType::Tool, ProjectType::Custom],
                ..plain_input("generic")
            },
        )
        .unwrap();
        assert!(
            generic
                .warnings
                .iter()
                .any(|w| w.starts_with("custom added nothing to AGENTS.md")),
            "{:?}",
            generic.warnings
        );
    }

    #[test]
    fn a_repeated_or_missing_type_is_refused_before_anything_is_written() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let twice = new(
            &ctx,
            &NewOrderInput {
                project_types: &[ProjectType::Tool, ProjectType::CvMl, ProjectType::Tool],
                ..plain_input("twice")
            },
        )
        .unwrap_err();
        assert_eq!(twice.code(), "invalid_input");
        assert_eq!(twice.field(), Some(Field::ProjectType));
        assert_eq!(
            twice.to_string(),
            "invalid input: project type tool is given twice"
        );
        let none = new(
            &ctx,
            &NewOrderInput {
                project_types: &[],
                ..plain_input("none")
            },
        );
        assert_eq!(field_of(none), Some(Field::ProjectType));
        assert!(!root.path().join("dev/twice").exists());
        assert!(!root.path().join("dev/none").exists());
        assert!(repo_orders::list(&ctx.conn, true).unwrap().is_empty());
    }

    #[test]
    fn several_types_without_a_scaffold_say_the_rest_is_written_nowhere() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let types = [ProjectType::Tool, ProjectType::CvMl];
        let bare = new(
            &ctx,
            &NewOrderInput {
                project_types: &types,
                no_scaffold: true,
                ..plain_input("bare")
            },
        )
        .unwrap();
        assert!(
            bare.warnings.contains(
                &"--no-scaffold writes no AGENTS.md: the order records tool; cv_ml is written nowhere"
                    .to_string()
            ),
            "{:?}",
            bare.warnings
        );
        std::fs::create_dir_all(root.path().join("dev/old")).unwrap();
        let adopted = new(
            &ctx,
            &NewOrderInput {
                project_types: &types,
                adopt: true,
                ..plain_input("old")
            },
        )
        .unwrap();
        assert!(
            adopted
                .warnings
                .iter()
                .any(|w| w.starts_with("--adopt writes no AGENTS.md")),
            "{:?}",
            adopted.warnings
        );
        let one = new(
            &ctx,
            &NewOrderInput {
                no_scaffold: true,
                ..plain_input("one")
            },
        )
        .unwrap();
        assert!(!one.warnings.iter().any(|w| w.contains("AGENTS")));
    }

    fn from_draft_input(slug: &str) -> NewOrderInput<'_> {
        NewOrderInput {
            slug,
            title: "J",
            price_minor: None,
            currency: None,
            cut_ratio: None,
            project_types: &[ProjectType::Tool],
            material_path: None,
            platform: None,
            external_id: None,
            client_words: None,
            from_draft: true,
            adopt: false,
            adopt_status: None,
            no_scaffold: false,
        }
    }

    #[test]
    fn from_draft_keeps_the_samples() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let d = drafts::new(&ctx, "job2", None, None, None).unwrap();
        let ddir = d.notes_path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(ddir.join("author-code")).unwrap();
        std::fs::write(ddir.join("author-code/a.py"), "print(1)").unwrap();
        std::fs::write(ddir.join("sample.pdf"), "pdf").unwrap();
        let created = new(&ctx, &from_draft_input("job2")).unwrap();
        let refs = root.path().join("dev/job2/references/draft");
        assert_eq!(
            std::fs::read_to_string(refs.join("author-code/a.py")).unwrap(),
            "print(1)"
        );
        assert!(refs.join("sample.pdf").is_file());
        assert!(!refs.join("NOTES.md").exists());
        assert!(!ddir.exists());
        let mut moved = created.moved_files.clone();
        moved.sort();
        assert_eq!(
            moved,
            vec![refs.join("author-code/a.py"), refs.join("sample.pdf")]
        );
        assert!(created
            .warnings
            .iter()
            .any(|w| w.contains("references/draft")));
    }

    #[test]
    fn from_draft_name_clash_fails_before_anything_moves() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let d = drafts::new(&ctx, "job3", None, None, None).unwrap();
        let ddir = d.notes_path.parent().unwrap().to_path_buf();
        std::fs::write(ddir.join("sample.pdf"), "new").unwrap();
        let dev = root.path().join("dev/job3");
        std::fs::create_dir_all(dev.join("references/draft")).unwrap();
        std::fs::write(dev.join("references/draft/sample.pdf"), "old").unwrap();
        let mut input = from_draft_input("job3");
        input.adopt = true;
        let err = new(&ctx, &input).unwrap_err();
        assert_eq!(err.code(), "invalid_input");
        assert!(ddir.join("sample.pdf").is_file());
        assert_eq!(
            std::fs::read_to_string(dev.join("references/draft/sample.pdf")).unwrap(),
            "old"
        );
        assert!(repo_orders::find_by_slug(&ctx.conn, "job3")
            .unwrap()
            .is_none());
        assert_eq!(draft_repo::list(&ctx.conn, false).unwrap().len(), 1);
    }

    #[test]
    fn state_machine() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "sm");
        assert_eq!(
            paid(&ctx, Some("sm"), None, None, None, None)
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        let o2 = start(&ctx, Some(&o.slug)).unwrap();
        assert_eq!(o2.status, OrderStatus::InProgress);
        assert!(o2.started_at.is_some());
        assert_eq!(start(&ctx, Some("sm")).unwrap_err().code(), "invalid_state");
        // deliver by hand for the test
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        let o3 = paid(
            &ctx,
            Some("sm"),
            Some("2026-09-28"),
            Some(75000),
            None,
            None,
        )
        .unwrap();
        assert_eq!(o3.status, OrderStatus::Paid);
        assert_eq!(o3.warranty_until.as_deref(), Some("2026-10-13"));
        assert_eq!(o3.price_minor, Some(75000));
        assert_eq!(repo::list_price_history(&ctx.conn, o.id).unwrap().len(), 1);
        assert_eq!(
            cancel(&ctx, Some("sm"), "x", true).unwrap_err().code(),
            "invalid_state"
        );
    }

    fn deliver(ctx: &Ctx, slug: &str) -> Order {
        let o = make(ctx, slug);
        start(ctx, Some(slug)).unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        o
    }

    #[test]
    fn paid_refuses_in_progress() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        make(&ctx, "ip");
        start(&ctx, Some("ip")).unwrap();
        for (ws, rc) in [
            (None, None),
            (Some("2026-09-10"), None),
            (None, Some("2026-09-10")),
        ] {
            assert_eq!(
                paid(&ctx, Some("ip"), None, None, ws, rc)
                    .unwrap_err()
                    .code(),
                "invalid_state"
            );
        }
    }

    #[test]
    fn warranty_start_moves_the_warranty() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        deliver(&ctx, "ws");
        assert_eq!(
            paid(&ctx, Some("ws"), None, None, Some("09-10"), None)
                .unwrap_err()
                .code(),
            "invalid_input"
        );
        let r = paid(
            &ctx,
            Some("ws"),
            Some("2026-09-28"),
            None,
            Some("2026-09-10"),
            None,
        )
        .unwrap();
        assert_eq!(r.status, OrderStatus::Paid);
        assert_eq!(r.paid_at.as_deref(), Some("2026-09-28"));
        assert_eq!(r.warranty_until.as_deref(), Some("2026-09-25"));
        // on a paid order it only recomputes
        let r = paid(&ctx, Some("ws"), None, None, Some("2026-10-01"), None).unwrap();
        assert_eq!(r.paid_at.as_deref(), Some("2026-09-28"));
        assert_eq!(r.warranty_until.as_deref(), Some("2026-10-16"));
        assert_eq!(
            paid(
                &ctx,
                Some("ws"),
                Some("2026-10-02"),
                None,
                Some("2026-10-01"),
                None
            )
            .unwrap_err()
            .code(),
            "invalid_input"
        );
        assert_eq!(
            paid(&ctx, Some("ws"), None, None, None, None)
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        let kinds: Vec<_> = show(&ctx, Some("ws"))
            .unwrap()
            .events
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, ["warranty_start", "warranty_start"]);
    }

    #[test]
    fn payout_is_recorded_once_and_tracked() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = deliver(&ctx, "po");
        // same-day payout together with the confirmation
        let same = deliver(&ctx, "same");
        let r = paid(
            &ctx,
            Some("same"),
            Some("2026-09-01"),
            None,
            None,
            Some("2026-09-01"),
        )
        .unwrap();
        assert_eq!(r.received_at.as_deref(), Some("2026-09-01"));
        assert!(!r.awaiting_payout());
        assert_eq!(same.id, r.id);
        // confirmed, payout later
        let r = paid(&ctx, Some("po"), Some("2026-09-01"), None, None, None).unwrap();
        assert!(r.awaiting_payout());
        let listed = list(&ctx, false).unwrap();
        let row = listed.iter().find(|l| l.order.id == o.id).unwrap();
        assert!(row.awaiting_payout && !row.unpaid);
        assert!(show(&ctx, Some("po")).unwrap().awaiting_payout);
        // an archived order awaiting payout stays in the default list
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Archived).unwrap();
        assert!(list(&ctx, false)
            .unwrap()
            .iter()
            .any(|l| l.order.id == o.id));
        assert_eq!(
            paid(&ctx, Some("po"), None, None, Some("2026-09-02"), None)
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        let r = paid(&ctx, Some("po"), None, None, None, Some("2026-09-20")).unwrap();
        assert_eq!(r.received_at.as_deref(), Some("2026-09-20"));
        assert_eq!(r.paid_at.as_deref(), Some("2026-09-01"));
        assert!(!r.awaiting_payout());
        assert!(!list(&ctx, false)
            .unwrap()
            .iter()
            .any(|l| l.order.id == o.id));
        // a second payout date is refused, as is a bad date
        assert_eq!(
            paid(&ctx, Some("po"), None, None, None, Some("2026-09-21"))
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        let q = make(&ctx, "q");
        assert_eq!(
            paid(&ctx, Some("q"), None, None, None, Some("2026-09-21"))
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        assert_eq!(
            paid(&ctx, Some("same"), None, None, None, Some("soon"))
                .unwrap_err()
                .code(),
            "invalid_input"
        );
        // cancelled then archived: never paid, never waiting
        repo_orders::set_status(&ctx.conn, q.id, OrderStatus::Archived).unwrap();
        assert!(!show(&ctx, Some("q")).unwrap().awaiting_payout);
        assert_eq!(
            paid(&ctx, Some("q"), None, None, None, Some("2026-09-21"))
                .unwrap_err()
                .code(),
            "invalid_state"
        );
    }

    #[test]
    fn change_and_note_and_scorecard() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "ch");
        let shown = change(&ctx, Some("ch"), "add export", 20000).unwrap();
        assert_eq!(shown.order.price_minor, Some(100000));
        assert_eq!(shown.requirement_changes.len(), 1);
        note(&ctx, Some("ch"), "client asked for csv").unwrap();
        let shown = show(&ctx, Some("ch")).unwrap();
        assert!(shown.order.notes.contains("client asked for csv"));
        assert!(shown.paths.job_md.unwrap().ends_with(".gig/JOB.md"));
        let sc = scorecard(
            &ctx,
            Some("ch"),
            &ScorecardInput {
                decisions: 3,
                repeat_questions: 0,
                cleanups: 0,
                report_reworks: 1,
                score: 4,
                note: None,
            },
        )
        .unwrap();
        assert_eq!(sc.check_rejections, Some(0));
        assert_eq!(sc.order_id, o.id);
        let c = cancel(&ctx, Some("ch"), "client vanished", false).unwrap();
        assert!(c.dry_run);
        let c = cancel(&ctx, Some("ch"), "client vanished", true).unwrap();
        assert_eq!(c.order.status, OrderStatus::Cancelled);
        assert!(list(&ctx, false).unwrap().is_empty());
        assert_eq!(list(&ctx, true).unwrap().len(), 1);
    }

    #[test]
    fn a_revision_counts_its_days_from_its_own_start() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = deliver(&ctx, "rev");
        repo_orders::set_text(&ctx.conn, o.id, "started_at", Some("2026-01-01T10:00:00Z")).unwrap();
        start(&ctx, Some("rev")).unwrap();
        let row = list(&ctx, false)
            .unwrap()
            .into_iter()
            .find(|l| l.order.id == o.id)
            .unwrap();
        assert_eq!(
            row.order.started_at.as_deref(),
            Some("2026-01-01T10:00:00Z")
        );
        assert_eq!(row.days_in_status, Some(0));
    }

    #[test]
    fn ls_counts_days_for_a_paid_order() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        deliver(&ctx, "pd");
        let today = clock::today();
        let date = clock::date_plus_days(&today, -3).unwrap();
        paid(&ctx, Some("pd"), Some(&date), None, None, None).unwrap();
        let row = list(&ctx, false).unwrap().into_iter().next().unwrap();
        assert_eq!(row.days_in_status, Some(3));
    }

    #[test]
    fn money_never_goes_negative() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        deliver(&ctx, "neg");
        let err = paid(&ctx, Some("neg"), None, Some(-80000), None, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid input: amount must not be negative"
        );
        let o = repo_orders::find_by_slug(&ctx.conn, "neg")
            .unwrap()
            .unwrap();
        assert_eq!(
            (o.status, o.price_minor),
            (OrderStatus::Delivered, Some(80000))
        );
        assert!(repo::list_price_history(&ctx.conn, o.id)
            .unwrap()
            .is_empty());

        make(&ctx, "ch");
        let err = change(&ctx, Some("ch"), "smaller", -100000).unwrap_err();
        assert_eq!(err.to_string(), "invalid input: price must not be negative");
        let shown = show(&ctx, Some("ch")).unwrap();
        assert_eq!(shown.order.price_minor, Some(80000));
        assert!(shown.requirement_changes.is_empty());
        assert_eq!(
            change(&ctx, Some("ch"), "free", -80000)
                .unwrap()
                .order
                .price_minor,
            Some(0)
        );

        let mut input = from_draft_input("np");
        input.from_draft = false;
        input.price_minor = None;
        new(&ctx, &input).unwrap();
        let err = change(&ctx, Some("np"), "extra", 500).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid input: np has no price to change; set one with gig price first"
        );
        assert_eq!(
            change(&ctx, Some("np"), "wording", 0)
                .unwrap()
                .requirement_changes
                .len(),
            1
        );
    }

    #[test]
    fn title_and_price_reason_are_required() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let mut input = from_draft_input("blank");
        input.from_draft = false;
        input.title = "  ";
        let err = new(&ctx, &input).unwrap_err();
        assert_eq!(err.to_string(), "invalid input: title is empty");
        assert!(repo_orders::find_by_slug(&ctx.conn, "blank")
            .unwrap()
            .is_none());
        assert!(!root.path().join("dev/blank").exists());
        make(&ctx, "pr");
        let err = price(&ctx, Some("pr"), 100, "   ").unwrap_err();
        assert_eq!(err.to_string(), "invalid input: reason is empty");
        let o = repo_orders::find_by_slug(&ctx.conn, "pr").unwrap().unwrap();
        assert!(repo::list_price_history(&ctx.conn, o.id)
            .unwrap()
            .is_empty());
    }

    fn field_of<T: std::fmt::Debug>(r: Result<T>) -> Option<Field> {
        r.unwrap_err().field()
    }

    fn scores(
        decisions: i64,
        repeat: i64,
        cleanups: i64,
        reworks: i64,
        score: i64,
    ) -> ScorecardInput {
        ScorecardInput {
            decisions,
            repeat_questions: repeat,
            cleanups,
            report_reworks: reworks,
            score,
            note: None,
        }
    }

    // The dashboard shows these under the form field they name.
    #[test]
    fn input_refusals_name_their_field() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let input = |slug| {
            let mut i = from_draft_input(slug);
            i.from_draft = false;
            i
        };
        let bad = NewOrderInput {
            slug: "Bad Slug",
            ..input("x")
        };
        assert_eq!(field_of(new(&ctx, &bad)), Some(Field::Slug));
        let blank = NewOrderInput {
            title: "  ",
            ..input("blank")
        };
        assert_eq!(field_of(new(&ctx, &blank)), Some(Field::Title));
        let negative = NewOrderInput {
            price_minor: Some(-1),
            ..input("neg")
        };
        assert_eq!(field_of(new(&ctx, &negative)), Some(Field::Price));
        std::fs::create_dir_all(root.path().join("dev/taken")).unwrap();
        assert_eq!(field_of(new(&ctx, &input("taken"))), Some(Field::Slug));
        assert_eq!(
            field_of(new(&ctx, &from_draft_input("ghost"))),
            Some(Field::Slug)
        );
        drafts::new(&ctx, "gone", None, None, None).unwrap();
        drafts::drop(&ctx, "gone", "no budget", true).unwrap();
        assert_eq!(
            field_of(new(&ctx, &from_draft_input("gone"))),
            Some(Field::Slug)
        );
        let unscaffolded = NewOrderInput {
            no_scaffold: true,
            ..input("bare")
        };
        new(&ctx, &unscaffolded).unwrap();
        assert_eq!(field_of(new(&ctx, &unscaffolded)), Some(Field::Slug));

        make(&ctx, "o");
        let o = Some("o");
        assert_eq!(field_of(price(&ctx, o, -1, "x")), Some(Field::Price));
        assert_eq!(field_of(price(&ctx, o, 1, " ")), Some(Field::Reason));
        assert_eq!(field_of(change(&ctx, o, " ", 0)), Some(Field::Description));
        assert_eq!(
            field_of(change(&ctx, o, "x", -80001)),
            Some(Field::PriceDelta)
        );
        assert_eq!(
            field_of(change(&ctx, Some("bare"), "x", 5)),
            Some(Field::PriceDelta)
        );
        assert_eq!(field_of(note(&ctx, o, " ")), Some(Field::Note));
        assert_eq!(field_of(cancel(&ctx, o, " ", true)), Some(Field::Reason));
        for (input, field) in [
            (scores(0, 0, 0, 0, 6), Field::Score),
            (scores(-1, 0, 0, 0, 3), Field::Decisions),
            (scores(0, -1, 0, 0, 3), Field::RepeatQuestions),
            (scores(0, 0, -1, 0, 3), Field::Cleanups),
            (scores(0, 0, 0, -1, 3), Field::ReportReworks),
        ] {
            assert_eq!(field_of(scorecard(&ctx, o, &input)), Some(field));
        }

        deliver(&ctx, "d");
        let d = Some("d");
        let amount = paid(&ctx, d, None, Some(-1), None, None);
        assert_eq!(field_of(amount), Some(Field::Amount));
        let date = paid(&ctx, d, Some("2026-13-45"), None, None, None);
        assert_eq!(field_of(date), Some(Field::Date));
    }

    // A refusal about the order rather than a value stays on the result
    // line.
    #[test]
    fn state_refusals_name_no_field() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        make(&ctx, "q");
        let q = Some("q");
        assert_eq!(field_of(paid(&ctx, q, None, None, None, None)), None);
        assert_eq!(field_of(note(&ctx, Some("nope"), "x")), None);
        cancel(&ctx, q, "gone", true).unwrap();
        assert_eq!(field_of(change(&ctx, q, "x", 0)), None);
        assert_eq!(field_of(cancel(&ctx, q, "x", true)), None);
    }
}
