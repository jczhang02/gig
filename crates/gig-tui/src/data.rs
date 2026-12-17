//! View models read from gig-core in one pass on every refresh (spec
//! section 4). Everything that depends on the date takes `today` so tests are
//! deterministic; `Snapshot::load` is the only place that reads the clock.

pub mod job_md;
pub mod money;

use gig_core::clock::{self, Zone};
use gig_core::models::{
    Artifact, Draft, DraftStatus, Event, Order, OrderStatus, Package, PackageKind,
    RequirementChange, Scorecard,
};
use gig_core::repo::{self, artifacts, drafts, events, orders, packages, scorecards};
use gig_core::services::Ctx;
use gig_core::Result;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use job_md::JobMd;
pub use money::Money;

/// Everything the views draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// `YYYY-MM-DD` the snapshot was computed for.
    pub today: String,
    // Instants are shown on the user's calendar, and `today` is that day.
    pub zone: Zone,
    /// All orders, archived and cancelled included, in database order
    /// (newest id first). Use `active_orders` / `history` for the views.
    pub orders: Vec<OrderRow>,
    /// All drafts, newest first. Use `open_drafts` for the Quote drafts
    /// group of the Orders list.
    pub drafts: Vec<Draft>,
    // By draft id. Read at load so drawing never touches the disk.
    pub last_notes_line: BTreeMap<i64, String>,
    // NOTES.md of each open draft, whole, for its Detail; by draft id.
    pub draft_notes: BTreeMap<i64, String>,
    pub money: Money,
    /// The code the totals are labelled with: the currency most orders are
    /// in, else `[general] default_currency` (no orders yet); empty means
    /// CNY. Changing the default relabels nothing already recorded.
    pub currency: String,
}

/// One order with everything its row and detail need.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderRow {
    pub order: Order,
    pub next_action: String,
    pub group: Group,
    /// Calendar days since the order entered its current status.
    pub days_in_status: Option<i64>,
    pub packages: Vec<Package>,
    pub artifacts: Vec<Artifact>,
    pub requirement_changes: Vec<RequirementChange>,
    /// Parsed from `orders.notes`, oldest first.
    pub notes: Vec<Note>,
    pub scorecard: Option<Scorecard>,
    pub events: Vec<Event>,
    pub job: JobMd,
}

/// Groups of the Orders list, in display order (TUI-SPEC 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// Delivered, not paid.
    Unpaid,
    /// Paid. Includes orders whose warranty has ended and wait for archiving
    /// (next action "archive"): they sit with the warranty group, after
    /// unpaid and before work in progress.
    Warranty,
    InProgress,
    Queued,
    // No order is in it: a group of its own so quote drafts take a heading
    // and a place in the order of groups like the orders above them.
    Drafts,
    /// Archived and cancelled; History only.
    Closed,
}

impl Group {
    pub fn of(status: OrderStatus) -> Self {
        match status {
            OrderStatus::Delivered => Group::Unpaid,
            OrderStatus::Paid => Group::Warranty,
            OrderStatus::InProgress => Group::InProgress,
            OrderStatus::Queued => Group::Queued,
            OrderStatus::Archived | OrderStatus::Cancelled => Group::Closed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Unpaid => "Owed",
            Group::Warranty => "In warranty",
            Group::InProgress => "In progress",
            Group::Queued => "Queued",
            Group::Drafts => "Quote drafts",
            Group::Closed => "Closed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entry<'a> {
    Order(&'a OrderRow),
    Draft(&'a Draft),
}

// Ids rather than positions, so the selection survives re-sorting on
// refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKey {
    Order(i64),
    Draft(i64),
}

impl<'a> Entry<'a> {
    pub fn key(&self) -> EntryKey {
        match self {
            Entry::Order(r) => EntryKey::Order(r.order.id),
            Entry::Draft(d) => EntryKey::Draft(d.id),
        }
    }

    pub fn group(&self) -> Group {
        match self {
            Entry::Order(r) => r.group,
            Entry::Draft(_) => Group::Drafts,
        }
    }

    pub fn slug(&self) -> &'a str {
        match self {
            Entry::Order(r) => &r.order.slug,
            Entry::Draft(d) => &d.slug,
        }
    }

    pub fn title(&self) -> &'a str {
        match self {
            Entry::Order(r) => &r.order.title,
            Entry::Draft(d) => d.title.as_deref().unwrap_or(""),
        }
    }

    pub fn days(&self, today: &str, zone: &Zone) -> Option<i64> {
        match self {
            Entry::Order(r) => r.days_in_status,
            Entry::Draft(d) => zone.days_since(&d.created_at, today),
        }
    }
}

/// One line of `orders.notes`, written by gig as `[<instant>] <text>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The stamp between the brackets; empty for text gig did not stamp.
    pub at: String,
    pub text: String,
}

/// Parsed JOB.md files kept between refreshes, keyed by path and checked
/// by modification time, so a refresh re-reads only files that changed
/// (most orders, archived ones above all, never change).
#[derive(Debug, Default)]
pub struct JobCache {
    entries: HashMap<PathBuf, (Option<SystemTime>, JobMd)>,
}

impl JobCache {
    /// The parsed file, re-read only when its mtime differs from last time.
    pub fn get(&mut self, path: &Path) -> JobMd {
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Some((seen, job)) = self.entries.get(path) {
            if mtime.is_some() && *seen == mtime {
                return job.clone();
            }
        }
        let job = JobMd::load(path);
        self.entries
            .insert(path.to_path_buf(), (mtime, job.clone()));
        job
    }

    /// Drop entries for paths no order uses any more.
    fn retain(&mut self, used: &HashSet<PathBuf>) {
        self.entries.retain(|p, _| used.contains(p));
    }
}

// The day a refresh counts days and money from: this machine's calendar,
// or one pinned day, so the snapshot artifact draws the same picture
// whichever day it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Calendar {
    Local,
    Pinned { zone: Zone, today: String },
}

impl Snapshot {
    pub fn load(ctx: &Ctx, calendar: &Calendar, cache: &mut JobCache) -> Result<Self> {
        let (zone, today) = match calendar {
            Calendar::Local => {
                let zone = Zone::local();
                let today = zone.today();
                (zone, today)
            }
            Calendar::Pinned { zone, today } => (zone.clone(), today.clone()),
        };
        Self::load_cached(ctx, &zone, &today, cache)
    }

    /// Read everything, computing day counts and money against `today`.
    pub fn load_at(ctx: &Ctx, zone: &Zone, today: &str) -> Result<Self> {
        Self::load_cached(ctx, zone, today, &mut JobCache::default())
    }

    /// `load_at` reusing JOB.md parses from earlier refreshes.
    pub fn load_cached(ctx: &Ctx, zone: &Zone, today: &str, cache: &mut JobCache) -> Result<Self> {
        let conn = &ctx.conn;
        let mut rows = Vec::new();
        let mut used = HashSet::new();
        for order in orders::list(conn, true)? {
            let id = order.id;
            let job = match job_md_path(&order) {
                Some(p) => {
                    let job = cache.get(&p);
                    used.insert(p);
                    job
                }
                None => JobMd::default(),
            };
            let events = events::list_for_order(conn, id)?;
            rows.push(OrderRow {
                next_action: order.next_action(today),
                group: Group::of(order.status),
                days_in_status: days_in_status(&order, &events, today, zone),
                packages: packages::list_for_order(conn, id)?,
                artifacts: artifacts::list_for_order(conn, id)?,
                requirement_changes: repo::list_requirement_changes(conn, id)?,
                notes: parse_notes(&order.notes),
                scorecard: scorecards::find(conn, id)?,
                events,
                job,
                order,
            });
        }
        cache.retain(&used);
        let raw: Vec<Order> = rows.iter().map(|r| r.order.clone()).collect();
        let drafts = drafts::list(conn, true)?;
        let draft_notes: BTreeMap<i64, String> = drafts
            .iter()
            .filter(|d| d.status == DraftStatus::Open)
            .filter_map(|d| Some((d.id, gig_core::services::drafts::read_notes(d)?)))
            .collect();
        let last_notes_line = draft_notes
            .iter()
            .filter_map(|(id, text)| Some((*id, last_line(text)?)))
            .collect();
        let currency = label_currency(&raw, &ctx.config.general.default_currency);
        let label = if currency.is_empty() {
            "CNY"
        } else {
            currency.as_str()
        };
        Ok(Self {
            today: today.to_string(),
            zone: zone.clone(),
            money: Money::compute(&raw, today, zone, label),
            orders: rows,
            drafts,
            last_notes_line,
            draft_notes,
            currency,
        })
    }

    /// Active orders (archived and cancelled ones are History's), sorted as
    /// TUI-SPEC 3.1.
    pub fn active_orders(&self) -> Vec<&OrderRow> {
        let mut v: Vec<&OrderRow> = self
            .orders
            .iter()
            .filter(|r| r.group != Group::Closed)
            .collect();
        sort_orders(&mut v);
        v
    }

    // Drafts oldest first, as the orders above sort by days descending.
    pub fn orders_list(&self) -> Vec<Entry<'_>> {
        let mut drafts: Vec<&Draft> = self.open_drafts().collect();
        let age = |d: &Draft| {
            self.zone
                .days_since(&d.created_at, &self.today)
                .unwrap_or(i64::MIN)
        };
        drafts.sort_by(|a, b| age(b).cmp(&age(a)).then(b.id.cmp(&a.id)));
        self.active_orders()
            .into_iter()
            .map(Entry::Order)
            .chain(drafts.into_iter().map(Entry::Draft))
            .collect()
    }

    /// The History view: every order, newest first.
    pub fn history(&self) -> Vec<&OrderRow> {
        let mut v: Vec<&OrderRow> = self.orders.iter().collect();
        v.sort_by(|a, b| {
            b.order
                .created_at
                .cmp(&a.order.created_at)
                .then(b.order.id.cmp(&a.order.id))
        });
        v
    }

    pub fn open_drafts(&self) -> impl Iterator<Item = &Draft> {
        self.drafts.iter().filter(|d| d.status == DraftStatus::Open)
    }

    /// The default currency code for labels.
    pub fn currency(&self) -> &str {
        if self.currency.is_empty() {
            "CNY"
        } else {
            &self.currency
        }
    }

    pub fn order(&self, id: i64) -> Option<&OrderRow> {
        self.orders.iter().find(|r| r.order.id == id)
    }
}

/// The currency most `orders` are recorded in (ties go to the default, then
/// to the alphabetically first); `default` when there are none.
pub fn label_currency(orders: &[Order], default: &str) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
    for o in orders.iter().filter(|o| !o.currency.is_empty()) {
        *counts.entry(o.currency.as_str()).or_default() += 1;
    }
    let top = counts.values().copied().max().unwrap_or(0);
    if top == 0 || counts.get(default) == Some(&top) {
        return default.to_string();
    }
    counts
        .into_iter()
        .find(|&(_, n)| n == top)
        .map(|(c, _)| c.to_string())
        .unwrap_or_else(|| default.to_string())
}

/// TUI-SPEC 3.1: unpaid, in warranty, in progress, queued (then closed);
/// within a group by days in status descending. Unknown days sort last in their group
/// and ties fall back to the newer id, so rows do not jump between refreshes.
pub fn sort_orders(rows: &mut [&OrderRow]) {
    rows.sort_by(|a, b| compare_rows(a, b));
}

fn compare_rows(a: &OrderRow, b: &OrderRow) -> Ordering {
    // Closed orders: archived before cancelled, each under its heading.
    let cancelled = |r: &OrderRow| r.order.status == OrderStatus::Cancelled;
    a.group
        .cmp(&b.group)
        .then_with(|| cancelled(a).cmp(&cancelled(b)))
        .then_with(|| {
            b.days_in_status
                .unwrap_or(i64::MIN)
                .cmp(&a.days_in_status.unwrap_or(i64::MIN))
        })
        .then(b.order.id.cmp(&a.order.id))
}

/// `<root>/.gig/JOB.md`, where root is the archive path for archived orders
/// (as `gig show` does) and the dev path otherwise.
pub fn job_md_path(order: &Order) -> Option<PathBuf> {
    let root = order
        .archive_path
        .as_deref()
        .filter(|_| order.status == OrderStatus::Archived)
        .or(order.dev_path.as_deref())?;
    Some(Path::new(root).join(".gig").join("JOB.md"))
}

/// The file `e` opens: `<dev_path>/.gig/JOB.md` (spec 2.1), only when it
/// exists, so the editor never creates a file the TUI should not write.
pub fn job_md_edit_path(order: &Order) -> std::result::Result<PathBuf, String> {
    let dev = order
        .dev_path
        .as_deref()
        .ok_or_else(|| format!("{} has no project directory", order.slug))?;
    let path = Path::new(dev).join(".gig").join("JOB.md");
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("{} does not exist", path.display()))
    }
}

pub fn days_in_status(o: &Order, events: &[Event], today: &str, zone: &Zone) -> Option<i64> {
    let revised = events
        .iter()
        .filter(|e| e.kind == events::REVISION_STARTED)
        .map(|e| e.at.as_str())
        .max();
    o.days_in_status(revised, today, zone)
}

pub(crate) fn day_part(stamp: &str, zone: &Zone) -> Option<String> {
    zone.day(stamp)
}

pub(crate) fn date_prefix(text: &str) -> Option<&str> {
    let d = text.trim().get(..10)?;
    clock::parse_date(d).ok().map(|_| d)
}

// Split `orders.notes` into entries. A note starts with `[stamp] text`
// (what `gig note` writes) or, in notes from before the first such line
// (v1), with a bare `YYYY-MM-DD text` or `YYYY-MM-DDThh:mm:ssZ text`.
// Other lines continue the previous note (a note text may contain
// newlines, and a line of it may start with a date).
pub fn parse_notes(notes: &str) -> Vec<Note> {
    let mut out: Vec<Note> = Vec::new();
    let mut stamped_seen = false;
    for line in notes.lines() {
        let bracketed = line
            .strip_prefix('[')
            .and_then(|rest| rest.split_once("] "))
            .filter(|(at, _)| date_prefix(at).is_some());
        let legacy = !stamped_seen;
        let bare = || {
            let (at, text) = line.split_once(' ')?;
            let rest = at.get(10..)?;
            (legacy && date_prefix(at).is_some() && (rest.is_empty() || rest.starts_with('T')))
                .then_some((at, text))
        };
        stamped_seen |= bracketed.is_some();
        let stamped = bracketed.or_else(bare);
        match (stamped, out.last_mut()) {
            (Some((at, text)), _) => out.push(Note {
                at: at.to_string(),
                text: text.to_string(),
            }),
            (None, Some(last)) => {
                last.text.push('\n');
                last.text.push_str(line);
            }
            (None, None) if !line.trim().is_empty() => out.push(Note {
                at: String::new(),
                text: line.to_string(),
            }),
            (None, None) => {}
        }
    }
    out
}

pub fn last_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentItem {
    // A date or an RFC 3339 instant, compared as text: a bare date counts
    // as the start of its day, which is all a date says.
    pub at: String,
    pub order_id: i64,
    pub slug: String,
    pub what: String,
}

// The sort is stable: items at the same instant keep source order, so a
// refresh never reorders them.
pub fn recent(s: &Snapshot) -> Vec<RecentItem> {
    let mut out = Vec::new();
    for r in s.orders.iter().filter(|r| r.order.status.is_active()) {
        let mut push = |at: &str, what: String| {
            out.push(RecentItem {
                at: at.to_string(),
                order_id: r.order.id,
                slug: r.order.slug.clone(),
                what,
            });
        };
        let o = &r.order;
        let price = o.price_minor.map(|p| format!(" {}", crate::text::money(p)));
        let price = price.as_deref().unwrap_or("");
        let lifecycle = [
            (Some(&o.created_at), "created".to_string()),
            (o.started_at.as_ref(), "started".to_string()),
            (o.delivered_at.as_ref(), "delivered".to_string()),
            (o.paid_at.as_ref(), format!("paid{price}")),
            (o.received_at.as_ref(), format!("received{price}")),
        ];
        for (at, what) in lifecycle {
            if let Some(at) = at {
                push(at, what);
            }
        }
        for p in &r.packages {
            let Some(at) = &p.sent_at else { continue };
            let what = match p.channel {
                Some(c) => format!("sent {} via {c}", p.kind),
                None => format!("sent {}", p.kind),
            };
            push(at, what);
        }
        let last_warranty = r
            .events
            .iter()
            .rposition(|e| e.kind == events::WARRANTY_START);
        for (i, e) in r.events.iter().enumerate() {
            let detail = e.detail.as_deref();
            let what = match e.kind.as_str() {
                events::CHECK_REJECTED => match detail {
                    Some(d) => format!("check rejected: {d}"),
                    None => "check rejected".to_string(),
                },
                // The send of the preview package says the same with its
                // channel.
                events::PREVIEW_SENT if preview_send_listed(&r.packages, detail) => continue,
                events::PREVIEW_SENT => "preview sent".to_string(),
                // Only the latest start set the warranty end on record.
                events::WARRANTY_START => match (Some(i) == last_warranty, &o.warranty_until) {
                    (true, Some(until)) => {
                        format!("warranty until {}", short_day(until, &s.zone))
                    }
                    _ => format!("warranty from {}", short_day(detail.unwrap_or(""), &s.zone)),
                },
                // `received_at` holds the same payout date.
                events::PAYOUT_RECEIVED if o.received_at.as_deref() == detail => continue,
                events::PAYOUT_RECEIVED => format!("received{price}"),
                _ => continue,
            };
            push(&e.at, what);
        }
        for n in r.notes.iter().filter(|n| !n.at.is_empty()) {
            let first = n.text.lines().next().unwrap_or("").trim();
            push(&n.at, crate::text::flatten(first));
        }
    }
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}

fn preview_send_listed(packages: &[Package], package_id: Option<&str>) -> bool {
    packages.iter().any(|p| {
        p.kind == PackageKind::Preview
            && p.sent_at.is_some()
            && Some(p.package_id.as_str()) == package_id
    })
}

pub fn short_day(stamp: &str, zone: &Zone) -> String {
    match zone.day(stamp) {
        Some(d) => d.get(5..).unwrap_or(&d).to_string(),
        None => stamp.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gig_core::models::ProjectType;

    pub(crate) fn order(id: i64, status: OrderStatus, price_minor: i64) -> Order {
        Order {
            id,
            slug: format!("o{id}"),
            title: format!("Order {id}"),
            material_path: None,
            platform: None,
            external_id: None,
            project_type: ProjectType::Tool,
            status,
            currency: "CNY".into(),
            price_minor: Some(price_minor),
            price: None,
            cut_ratio: 0.6,
            dev_path: None,
            archive_path: None,
            client_words: None,
            notes: String::new(),
            created_at: "2026-09-01T00:00:00Z".into(),
            started_at: None,
            delivered_at: None,
            paid_at: None,
            received_at: None,
            warranty_until: None,
            archived_at: None,
            cancelled_at: None,
            cancel_reason: None,
            legacy_id: None,
        }
        .with_price()
    }

    fn row(o: Order, today: &str) -> OrderRow {
        OrderRow {
            next_action: o.next_action(today),
            group: Group::of(o.status),
            days_in_status: days_in_status(&o, &[], today, &Zone::utc()),
            packages: vec![],
            artifacts: vec![],
            requirement_changes: vec![],
            notes: vec![],
            scorecard: None,
            events: vec![],
            job: JobMd::default(),
            order: o,
        }
    }

    pub(crate) fn snapshot_of(orders: &[Order], today: &str) -> Snapshot {
        Snapshot {
            today: today.into(),
            zone: Zone::utc(),
            money: Money::compute(orders, today, &Zone::utc(), "CNY"),
            orders: orders.iter().cloned().map(|o| row(o, today)).collect(),
            currency: "CNY".into(),
            ..Snapshot::default()
        }
    }

    /// The sort-test snapshot, for view and key tests elsewhere in the crate.
    pub(crate) fn sample_snapshot(today: &str) -> Snapshot {
        snapshot(today)
    }

    fn snapshot(today: &str) -> Snapshot {
        let mut v = Vec::new();
        let mut q_old = order(1, OrderStatus::Queued, 1);
        q_old.created_at = "2026-09-01T00:00:00Z".into();
        v.push(q_old);
        let mut q_new = order(2, OrderStatus::Queued, 1);
        q_new.created_at = "2026-09-20T00:00:00Z".into();
        v.push(q_new);
        let mut w = order(3, OrderStatus::Paid, 1);
        w.paid_at = Some("2026-09-25".into());
        w.received_at = Some("2026-09-25".into());
        w.warranty_until = Some("2026-10-10".into());
        v.push(w);
        let mut due = order(4, OrderStatus::Paid, 1);
        due.paid_at = Some("2026-08-01".into());
        due.received_at = Some("2026-08-01".into());
        due.warranty_until = Some("2026-08-16".into());
        v.push(due);
        let mut p = order(5, OrderStatus::InProgress, 1);
        p.started_at = Some("2026-09-10T09:00:00Z".into());
        v.push(p);
        let mut u1 = order(6, OrderStatus::Delivered, 1);
        u1.delivered_at = Some("2026-09-28T23:00:00Z".into());
        v.push(u1);
        let mut u2 = order(7, OrderStatus::Delivered, 1);
        u2.delivered_at = Some("2026-08-01T00:00:00Z".into());
        v.push(u2);
        let mut a = order(8, OrderStatus::Archived, 1);
        a.archived_at = Some("2026-09-01T00:00:00Z".into());
        a.created_at = "2026-07-01T00:00:00Z".into();
        v.push(a);
        let mut c = order(9, OrderStatus::Cancelled, 1);
        c.cancelled_at = Some("2026-09-02T00:00:00Z".into());
        c.created_at = "2026-09-26T00:00:00Z".into();
        v.push(c);
        // Unknown days in the unpaid group sort last within it.
        v.push(order(10, OrderStatus::Delivered, 1));
        Snapshot {
            today: today.into(),
            zone: Zone::utc(),
            money: Money::compute(&v, today, &Zone::utc(), "CNY"),
            orders: v.into_iter().rev().map(|o| row(o, today)).collect(),
            drafts: vec![],
            last_notes_line: BTreeMap::new(),
            draft_notes: BTreeMap::new(),
            currency: "CNY".into(),
        }
    }

    pub(crate) fn draft(id: i64, slug: &str, created_at: &str) -> Draft {
        Draft {
            id,
            slug: slug.into(),
            title: Some(format!("Draft {id}")),
            material_path: None,
            project_type: None,
            notes_dir: "/nonexistent".into(),
            status: DraftStatus::Open,
            drop_reason: None,
            notes_snapshot: None,
            promoted_order_id: None,
            created_at: created_at.into(),
            closed_at: None,
        }
    }

    fn ids(rows: &[&OrderRow]) -> Vec<i64> {
        rows.iter().map(|r| r.order.id).collect()
    }

    #[test]
    fn orders_sort_by_group_then_days() {
        let s = snapshot("2026-09-29");
        let list = s.active_orders();
        // unpaid (59 days, 1 day, unknown), paid (archive due 59, warranty 4),
        // in progress, queued (28 days, 9 days).
        assert_eq!(ids(&list), vec![7, 6, 10, 4, 3, 5, 1, 2]);
        let groups: Vec<Group> = list.iter().map(|r| r.group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(list[0].days_in_status, Some(59));
        assert_eq!(list[1].days_in_status, Some(1));
        assert_eq!(list[3].next_action, "archive");
        assert_eq!(list[4].next_action, "warranty until 2026-10-10");
        assert_eq!(list[4].days_in_status, Some(4));
    }

    #[test]
    fn the_orders_list_ends_with_open_drafts_oldest_first() {
        let mut s = snapshot("2026-09-29");
        s.drafts = vec![
            draft(23, "dr-new", "2026-09-28T00:00:00Z"),
            draft(22, "dr-old", "2026-09-01T00:00:00Z"),
            draft(21, "dr-same-day", "2026-09-28T09:00:00Z"),
            Draft {
                status: DraftStatus::Promoted,
                ..draft(20, "dr-promoted", "2026-08-01T00:00:00Z")
            },
        ];
        let list = s.orders_list();
        let keys: Vec<EntryKey> = list.iter().map(Entry::key).collect();
        // Archived and cancelled orders are History's; drafts follow the
        // queued orders, the oldest first, a tie to the newer id.
        assert_eq!(
            keys,
            [7, 6, 10, 4, 3, 5, 1, 2]
                .map(EntryKey::Order)
                .into_iter()
                .chain([22, 23, 21].map(EntryKey::Draft))
                .collect::<Vec<_>>()
        );
        let groups: Vec<Group> = list.iter().map(Entry::group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]), "{groups:?}");
        let d = list.last().unwrap();
        assert_eq!(
            (d.group(), d.slug(), d.title()),
            (Group::Drafts, "dr-same-day", "Draft 21")
        );
        assert_eq!(list[8].days(&s.today, &s.zone), Some(28));
        assert_eq!(list[0].days(&s.today, &s.zone), Some(59));
        assert_eq!(Group::Drafts.label(), "Quote drafts");
        assert_eq!(Group::Unpaid.label(), "Owed");
        assert_eq!(Group::Warranty.label(), "In warranty");
    }

    #[test]
    fn last_line_skips_trailing_blanks() {
        assert_eq!(last_line("# a\n\n- b  \n\n  \n").as_deref(), Some("- b"));
        assert_eq!(last_line("\n \n"), None);
    }

    fn event(order_id: i64, kind: &str, detail: Option<&str>, at: &str) -> Event {
        Event {
            id: 0,
            order_id,
            kind: kind.into(),
            detail: detail.map(str::to_string),
            at: at.into(),
        }
    }

    pub(crate) fn package(kind: PackageKind, id: &str, sent_at: Option<&str>) -> Package {
        Package {
            id: 1,
            order_id: 1,
            package_id: id.into(),
            kind,
            dir: String::new(),
            manifest_path: String::new(),
            zip_path: String::new(),
            zip_sha256: None,
            file_count: None,
            status: if sent_at.is_some() {
                gig_core::models::PackageStatus::Sent
            } else {
                gig_core::models::PackageStatus::Checked
            },
            checked_at: None,
            sent_at: sent_at.map(str::to_string),
            channel: sent_at.map(|_| gig_core::models::Channel::Pan),
            uploader: None,
            remote_url: None,
            short_url: None,
            expires_at: None,
            created_at: "2026-09-01T00:00:00Z".into(),
            updated_at: "2026-09-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn recent_is_newest_first_from_dates_sends_events_and_notes() {
        let today = "2026-12-16";
        let mut paid = order(1, OrderStatus::Paid, 160_000);
        paid.slug = "soil".into();
        paid.created_at = "2026-11-28T09:00:00Z".into();
        paid.started_at = Some("2026-11-29T09:00:00Z".into());
        paid.delivered_at = Some("2026-12-10T05:00:00Z".into());
        paid.paid_at = Some("2026-12-12".into());
        paid.received_at = Some("2026-12-14".into());
        paid.warranty_until = Some("2026-12-31".into());
        paid.notes = "[2026-12-15T11:00:00Z] 客户确认收到\nsecond line\nlegacy text\n".into();
        let mut r = row(paid, today);
        r.notes = parse_notes(&r.order.notes);
        r.packages = vec![
            package(PackageKind::Full, "soil-v1", Some("2026-12-10T05:00:00Z")),
            package(
                PackageKind::Preview,
                "soil-p1",
                Some("2026-12-05T08:00:00Z"),
            ),
            package(PackageKind::Full, "soil-v0", None),
        ];
        r.events = vec![
            event(
                1,
                "check_rejected",
                Some("soil-v0: secrets in .env"),
                "2026-12-04T10:00:00Z",
            ),
            // Covered by the preview package's send.
            event(1, "preview_sent", Some("soil-p1"), "2026-12-05T08:00:00Z"),
            event(1, "preview_sent", Some("gone-p0"), "2026-12-03T08:00:00Z"),
            event(
                1,
                "warranty_start",
                Some("2026-12-01"),
                "2026-12-12T10:00:00Z",
            ),
            event(
                1,
                "warranty_start",
                Some("2026-12-02"),
                "2026-12-13T10:00:00Z",
            ),
            // Covered by `received_at`.
            event(
                1,
                "payout_received",
                Some("2026-12-14"),
                "2026-12-14T12:00:00Z",
            ),
            event(1, "unknown_kind", None, "2026-12-16T00:00:00Z"),
        ];
        let mut queued = order(2, OrderStatus::Queued, 80_000);
        queued.slug = "tk".into();
        queued.created_at = "2026-12-14T09:00:00Z".into();
        queued.price_minor = None;
        let mut closed = order(3, OrderStatus::Archived, 1);
        closed.created_at = "2026-12-16T09:00:00Z".into();
        let s = Snapshot {
            today: today.into(),
            orders: vec![row(closed, today), row(queued, today), r],
            ..Snapshot::default()
        };
        let items = recent(&s);
        let got: Vec<(&str, &str, &str)> = items
            .iter()
            .map(|i| (&i.at[..], &i.slug[..], &i.what[..]))
            .collect();
        let want = vec![
            ("2026-12-15T11:00:00Z", "soil", "客户确认收到"),
            ("2026-12-14T09:00:00Z", "tk", "created"),
            ("2026-12-14", "soil", "received 1,600"),
            ("2026-12-13T10:00:00Z", "soil", "warranty until 12-31"),
            ("2026-12-12T10:00:00Z", "soil", "warranty from 12-01"),
            ("2026-12-12", "soil", "paid 1,600"),
            ("2026-12-10T05:00:00Z", "soil", "delivered"),
            ("2026-12-10T05:00:00Z", "soil", "sent full via pan"),
            ("2026-12-05T08:00:00Z", "soil", "sent preview via pan"),
            (
                "2026-12-04T10:00:00Z",
                "soil",
                "check rejected: soil-v0: secrets in .env",
            ),
            ("2026-12-03T08:00:00Z", "soil", "preview sent"),
            ("2026-11-29T09:00:00Z", "soil", "started"),
            ("2026-11-28T09:00:00Z", "soil", "created"),
        ];
        assert_eq!(got, want);
        // A price-less order says what happened without an amount.
        let mut s = s;
        s.orders[1].order.paid_at = Some("2026-12-15".into());
        let items = recent(&s);
        assert!(
            items.iter().any(|i| i.slug == "tk" && i.what == "paid"),
            "{items:?}"
        );
        let utc = Zone::utc();
        assert_eq!(short_day("2026-12-31", &utc), "12-31");
        assert_eq!(short_day("2026-12-31T23:00:00Z", &utc), "12-31");
        assert_eq!(
            short_day("2026-12-31T23:00:00Z", &Zone::fixed_hours(2)),
            "01-01"
        );
        assert_eq!(short_day("bogus", &utc), "bogus");
    }

    #[test]
    fn history_is_newest_first() {
        let s = snapshot("2026-09-29");
        let h = s.history();
        assert_eq!(h.len(), 10);
        assert_eq!(h[0].order.id, 9);
        assert_eq!(h[1].order.id, 2);
        assert_eq!(h.last().unwrap().order.id, 8);
    }

    #[test]
    fn days_accept_dates_and_instants() {
        let utc = Zone::utc();
        assert_eq!(utc.days_since("2026-09-28", "2026-09-29"), Some(1));
        assert_eq!(
            utc.days_since("2026-09-28T23:59:59Z", "2026-09-29"),
            Some(1)
        );
        assert_eq!(utc.days_since("2025-12-31", "2026-01-01"), Some(1));
        assert_eq!(utc.days_since("bogus", "2026-09-29"), None);
        assert_eq!(day_part("2026-09-02", &utc).as_deref(), Some("2026-09-02"));
        assert_eq!(day_part("2026-9-2", &utc), None);
    }

    #[test]
    fn notes_split_on_bare_dates() {
        let text = "核验并修改现有 Python 光谱分析流程\n2026-08-22 模型优化阶段完成\n2026-08-22 Phase 3 完成\nsecond line\n2026-08-23T09:00:00Z instant\n2026-08-24: not a stamp\n20260825 nor this\n[2026-08-21T15:34:31Z] quote draft\n";
        let n = parse_notes(text);
        let got: Vec<(&str, &str)> = n.iter().map(|n| (n.at.as_str(), n.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                ("", "核验并修改现有 Python 光谱分析流程"),
                ("2026-08-22", "模型优化阶段完成"),
                ("2026-08-22", "Phase 3 完成\nsecond line"),
                (
                    "2026-08-23T09:00:00Z",
                    "instant\n2026-08-24: not a stamp\n20260825 nor this"
                ),
                ("2026-08-21T15:34:31Z", "quote draft"),
            ]
        );
    }

    #[test]
    fn notes_split_on_stamps() {
        let text = "[2026-09-01T10:00:00Z] first\n[2026-09-02T10:00:00Z] second\nwith a second line\n[2026-09-03T00:00:00Z] [bracket] text\n";
        let n = parse_notes(text);
        assert_eq!(n.len(), 3);
        assert_eq!(n[0].at, "2026-09-01T10:00:00Z");
        assert_eq!(n[1].text, "second\nwith a second line");
        assert_eq!(n[2].text, "[bracket] text");
        // A line of a gig note may start with a date; it stays in the note.
        let n =
            parse_notes("[2026-12-17T14:56:08Z] client called\n2026-12-30 is the new deadline\n");
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].text, "client called\n2026-12-30 is the new deadline");
        let legacy = parse_notes("free text from v1\n");
        assert_eq!(legacy[0].at, "");
        assert_eq!(legacy[0].text, "free text from v1");
        assert!(parse_notes("").is_empty());
    }

    #[test]
    fn job_md_path_follows_status() {
        let mut o = order(1, OrderStatus::InProgress, 1);
        assert_eq!(job_md_path(&o), None);
        o.dev_path = Some("/dev/x".into());
        o.archive_path = Some("/archive/x".into());
        assert_eq!(job_md_path(&o).unwrap(), Path::new("/dev/x/.gig/JOB.md"));
        o.status = OrderStatus::Archived;
        assert_eq!(
            job_md_path(&o).unwrap(),
            Path::new("/archive/x/.gig/JOB.md")
        );
    }

    #[test]
    fn load_reads_repos_and_job_md() {
        use gig_core::config::{Config, Paths};
        use gig_core::repo::orders::NewOrder;

        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("dev").join("tk");
        std::fs::create_dir_all(dev.join(".gig")).unwrap();
        std::fs::write(
            dev.join(".gig").join("JOB.md"),
            "## 待客户确认\n\n- 2026-09-20: 输出 PNG 吗?\n\n## 状态\n\n- 2026-09-21: 预览完成.\n",
        )
        .unwrap();
        let ctx = Ctx {
            paths: Paths::under_root(dir.path()),
            config: Config::default(),
            conn: gig_core::db::open_in_memory().unwrap(),
        };
        let dev_s = dev.to_string_lossy().into_owned();
        let order = orders::insert(
            &ctx.conn,
            &NewOrder {
                id: None,
                slug: "tk",
                title: "图像去噪",
                material_path: None,
                platform: None,
                external_id: None,
                project_type: gig_core::models::ProjectType::Tool,
                status: OrderStatus::Delivered,
                currency: "CNY",
                price_minor: Some(80000),
                cut_ratio: 0.6,
                dev_path: Some(&dev_s),
                archive_path: None,
                client_words: None,
                notes: "",
                created_at: "2026-09-01T00:00:00Z",
                started_at: None,
                delivered_at: Some("2026-09-22T00:00:00Z"),
                paid_at: None,
                received_at: None,
                warranty_until: None,
                archived_at: None,
                cancelled_at: None,
                cancel_reason: None,
                legacy_id: None,
            },
        )
        .unwrap();
        orders::append_note(&ctx.conn, order.id, "2026-09-23T00:00:00Z", "client ok").unwrap();
        repo::insert_requirement_change(
            &ctx.conn,
            order.id,
            "add TIFF",
            5000,
            "2026-09-24T00:00:00Z",
        )
        .unwrap();

        let s = Snapshot::load_at(&ctx, &Zone::utc(), "2026-09-29").unwrap();
        assert_eq!(s.today, "2026-09-29");
        let r = s.order(order.id).unwrap();
        assert_eq!(r.group, Group::Unpaid);
        assert_eq!(r.days_in_status, Some(7));
        assert_eq!(r.next_action, "await client confirmation");
        assert!(r.job.found);
        assert_eq!(r.job.latest_status(), Some("2026-09-21: 预览完成."));
        assert_eq!(r.job.open_questions, vec!["2026-09-20: 输出 PNG 吗?"]);
        assert_eq!(r.notes.len(), 1);
        assert_eq!(r.requirement_changes.len(), 1);
        assert_eq!(s.money.outstanding.gross, 80000);
        assert_eq!(s.money.outstanding.take_home, 48000);
        assert!(s.drafts.is_empty());
    }

    #[test]
    fn totals_are_labelled_with_the_orders_currency() {
        let mut a = order(1, OrderStatus::Paid, 100);
        a.currency = "CNY".into();
        let mut b = order(2, OrderStatus::Paid, 100);
        b.currency = "CNY".into();
        let mut c = order(3, OrderStatus::Paid, 100);
        c.currency = "USD".into();
        // A new default relabels nothing already recorded.
        assert_eq!(
            label_currency(&[a.clone(), b.clone(), c.clone()], "ZZZ"),
            "CNY"
        );
        // A tie goes to the default.
        assert_eq!(label_currency(&[a.clone(), c.clone()], "USD"), "USD");
        // No orders: the default.
        assert_eq!(label_currency(&[], "EUR"), "EUR");
    }
}
