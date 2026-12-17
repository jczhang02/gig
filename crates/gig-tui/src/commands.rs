// The command registry (TUI-SPEC section 5). One row per command decides
// its key, its menu description, whether it applies to the selection and
// what it does; the single keys, the `/` menu, the shortcuts panel and the
// key hints on a row's `Next` line all read it, so they never disagree.

use crate::actions::{self, Action, Effect, SendStep};
use crate::app::{Outcome, UiState};
use crate::data::{self, OrderRow};
use crate::dock::{Focus, Panel, ResultLine};
use crate::fuzzy;
use crate::upload;
use gig_core::models::{Draft, OrderStatus};

#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    None,
    Order(&'a OrderRow),
    Draft(&'a Draft),
}

impl<'a> Subject<'a> {
    pub fn order(self) -> Option<&'a OrderRow> {
        match self {
            Subject::Order(r) => Some(r),
            _ => None,
        }
    }

    pub fn draft(self) -> Option<&'a Draft> {
        match self {
            Subject::Draft(d) => Some(d),
            _ => None,
        }
    }

    fn slug(self) -> &'a str {
        match self {
            Subject::Order(r) => &r.order.slug,
            Subject::Draft(d) => &d.slug,
            Subject::None => "the selected order",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Order,
    Package,
    Draft,
    Global,
}

pub struct Command {
    pub name: &'static str,
    pub key: &'static str,
    pub group: Group,
    pub label: &'static str,
    // Shorter than `label`: the `Next` line has few cells to spare.
    pub hint: &'static str,
    describe: fn(Subject) -> String,
    applies: fn(Subject) -> Result<(), &'static str>,
    run: fn(&mut UiState) -> Outcome,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "/{}", self.name)
    }
}

impl Command {
    pub fn describe(&self, s: Subject) -> String {
        (self.describe)(s)
    }

    pub fn applies(&self, s: Subject) -> Result<(), &'static str> {
        (self.applies)(s)
    }
}

const NEEDS_ORDER: &str = "needs an order";

fn always(_: Subject) -> Result<(), &'static str> {
    Ok(())
}

fn any_order(s: Subject) -> Result<(), &'static str> {
    s.order().map(|_| ()).ok_or(NEEDS_ORDER)
}

fn status_in(s: Subject, ok: &[OrderStatus], why: &'static str) -> Result<(), &'static str> {
    let r = s.order().ok_or(NEEDS_ORDER)?;
    if ok.contains(&r.order.status) {
        Ok(())
    } else {
        Err(why)
    }
}

// gig-core's own rules (orders::change, artifacts::upload): archived and
// cancelled orders take no more work.
fn active(s: Subject) -> Result<(), &'static str> {
    let r = s.order().ok_or(NEEDS_ORDER)?;
    if r.order.status.is_active() {
        Ok(())
    } else {
        Err("needs an active order")
    }
}

fn checked_package(s: Subject) -> Result<(), &'static str> {
    let r = s.order().ok_or(NEEDS_ORDER)?;
    if upload::checked_packages(r).is_empty() {
        Err("needs a checked package")
    } else {
        Ok(())
    }
}

fn job_md(s: Subject) -> Result<(), &'static str> {
    let r = s.order().ok_or(NEEDS_ORDER)?;
    if r.order.dev_path.is_none() {
        return Err("needs a project directory");
    }
    data::job_md_edit_path(&r.order)
        .map(|_| ())
        .map_err(|_| "needs .gig/JOB.md")
}

fn link(s: Subject) -> Result<(), &'static str> {
    let r = s.order().ok_or(NEEDS_ORDER)?;
    actions::latest_link(r)
        .map(|_| ())
        .ok_or("needs a link; the order has none")
}

fn quote_draft(s: Subject) -> Result<(), &'static str> {
    s.draft().map(|_| ()).ok_or("needs a quote draft")
}

fn order_row(ui: &UiState) -> Option<&OrderRow> {
    ui.subject().order()
}

fn slug_of(ui: &UiState) -> Option<String> {
    order_row(ui).map(|r| r.order.slug.clone())
}

fn open_dialog(ui: &mut UiState, d: Option<crate::dialog::Dialog>) -> Outcome {
    if let Some(d) = d {
        ui.open_dialog(d);
    }
    Outcome::None
}

fn open_form(ui: &mut UiState, f: Option<crate::form::Form>) -> Outcome {
    if let Some(f) = f {
        actions::open(ui, f);
    }
    Outcome::None
}

// One upload at a time (TUI-SPEC section 6): refused before the package
// dialog or the path form, so nothing is filled in only to be refused.
fn refuse_second_upload(ui: &mut UiState) -> bool {
    let Some(running) = &ui.upload else {
        return false;
    };
    ui.result = Some(upload::refuse_second(running));
    true
}

// The worker records the order's send when its upload ends; a lifecycle
// change of the same order meanwhile is refused here, so the user sees one
// outcome at a time (gig-core keeps such a change if one comes from
// elsewhere).
fn refuse_during_upload(ui: &mut UiState) -> bool {
    let Some(refusal) = upload::busy_with(ui.upload.as_ref(), slug_of(ui).as_deref()) else {
        return false;
    };
    ui.result = Some(refusal);
    true
}

pub const ALL: &[Command] = &[
    Command {
        name: "start",
        key: "s",
        group: Group::Order,
        label: "start",
        hint: "start",
        describe: |s| match s.order().map(|r| r.order.status) {
            Some(OrderStatus::Delivered) => format!("Start a revision of {}", s.slug()),
            _ => format!("Start work on {}", s.slug()),
        },
        applies: |s| {
            status_in(
                s,
                &[OrderStatus::Queued, OrderStatus::Delivered],
                "needs a queued or delivered order",
            )
        },
        run: |ui| {
            if refuse_during_upload(ui) {
                return Outcome::None;
            }
            let d = order_row(ui).map(actions::start_dialog);
            open_dialog(ui, d)
        },
    },
    Command {
        name: "paid",
        key: "p",
        group: Group::Order,
        label: "paid",
        hint: "paid",
        describe: |s| format!("Record a payment for {}", s.slug()),
        applies: |s| status_in(s, &[OrderStatus::Delivered], "needs a delivered order"),
        // The snapshot's date, so the dialog and the list agree on today.
        run: |ui| {
            if refuse_during_upload(ui) {
                return Outcome::None;
            }
            let today = ui.data.today.clone();
            let d = order_row(ui).map(|r| actions::paid_dialog(r, &today));
            open_dialog(ui, d)
        },
    },
    Command {
        name: "price",
        key: "$",
        group: Group::Order,
        label: "price",
        hint: "price",
        describe: |s| format!("Change the recorded price of {}", s.slug()),
        applies: any_order,
        run: |ui| {
            let f = order_row(ui).map(actions::price_form);
            open_form(ui, f)
        },
    },
    Command {
        name: "change",
        key: "c",
        group: Group::Order,
        label: "change",
        hint: "change",
        describe: |s| format!("Record a requirement change for {}", s.slug()),
        applies: active,
        run: |ui| {
            let f = order_row(ui).map(actions::change_form);
            open_form(ui, f)
        },
    },
    Command {
        name: "note",
        key: "n",
        group: Group::Order,
        label: "note",
        hint: "note",
        describe: |s| format!("Add a note to {}", s.slug()),
        applies: any_order,
        run: |ui| {
            let f = order_row(ui).map(actions::note_form);
            open_form(ui, f)
        },
    },
    Command {
        name: "score",
        key: "k",
        group: Group::Order,
        label: "score",
        hint: "score",
        describe: |s| format!("Record the scorecard of {}", s.slug()),
        applies: |s| {
            status_in(
                s,
                &[OrderStatus::Paid, OrderStatus::Archived],
                "needs a paid order",
            )
        },
        run: |ui| {
            let f = order_row(ui).map(actions::scorecard_form);
            open_form(ui, f)
        },
    },
    Command {
        name: "cancel",
        key: "x",
        group: Group::Order,
        label: "cancel",
        hint: "cancel",
        describe: |s| format!("Cancel {}, with a reason", s.slug()),
        applies: |s| {
            status_in(
                s,
                &[OrderStatus::Queued, OrderStatus::InProgress],
                "needs a queued or in-progress order",
            )
        },
        run: |ui| {
            if refuse_during_upload(ui) {
                return Outcome::None;
            }
            let f = order_row(ui).map(actions::cancel_form);
            open_form(ui, f)
        },
    },
    Command {
        name: "archive",
        key: "A",
        group: Group::Order,
        label: "archive preview",
        hint: "archive",
        describe: |s| format!("Preview archiving {}", s.slug()),
        applies: |s| {
            status_in(
                s,
                &[OrderStatus::Paid, OrderStatus::Cancelled],
                "needs a paid or cancelled order",
            )
        },
        run: |ui| match slug_of(ui) {
            Some(slug) => Outcome::Act(Effect::Call(Action::ArchivePreview { slug })),
            None => Outcome::None,
        },
    },
    Command {
        name: "upload",
        key: "u",
        group: Group::Package,
        label: "upload",
        hint: "upload",
        describe: |s| format!("Upload a checked package of {}", s.slug()),
        applies: checked_package,
        run: |ui| {
            if refuse_second_upload(ui) {
                return Outcome::None;
            }
            let d = order_row(ui).map(|r| actions::package_pick(r, SendStep::Upload));
            open_dialog(ui, d)
        },
    },
    Command {
        name: "sent",
        key: "m",
        group: Group::Package,
        label: "mark sent",
        hint: "mark sent",
        describe: |s| format!("Record a package of {} as sent by hand", s.slug()),
        applies: checked_package,
        run: |ui| {
            if refuse_during_upload(ui) {
                return Outcome::None;
            }
            let d = order_row(ui).map(|r| actions::package_pick(r, SendStep::Sent));
            open_dialog(ui, d)
        },
    },
    Command {
        name: "artifact",
        key: "U",
        group: Group::Package,
        label: "upload artifact",
        hint: "artifact",
        describe: |s| format!("Upload an extra file for {}", s.slug()),
        applies: active,
        run: |ui| {
            if refuse_second_upload(ui) {
                return Outcome::None;
            }
            let f = slug_of(ui).map(|slug| actions::artifact_form(&slug));
            open_form(ui, f)
        },
    },
    Command {
        name: "edit",
        key: "e",
        group: Group::Order,
        label: "edit JOB.md",
        hint: "JOB.md",
        describe: |s| format!("Edit the JOB.md of {} in $EDITOR", s.slug()),
        applies: job_md,
        run: |ui| {
            let Some(r) = order_row(ui) else {
                return Outcome::None;
            };
            match data::job_md_edit_path(&r.order) {
                Ok(p) => Outcome::Act(Effect::EditFile(p)),
                Err(why) => {
                    ui.result = Some(ResultLine::refused(format!("edit JOB.md: {why}")));
                    Outcome::None
                }
            }
        },
    },
    Command {
        name: "copy",
        key: "y",
        group: Group::Order,
        label: "copy link",
        hint: "copy link",
        describe: |s| format!("Copy the latest link of {}", s.slug()),
        applies: link,
        run: |ui| match order_row(ui).and_then(actions::latest_link) {
            Some(l) => Outcome::Act(Effect::Copy(l)),
            None => Outcome::None,
        },
    },
    Command {
        name: "new",
        key: "N",
        group: Group::Order,
        label: "new order",
        hint: "new order",
        describe: |_| "Register a new order".into(),
        applies: always,
        run: |ui| open_form(ui, Some(actions::new_order_form(None))),
    },
    Command {
        name: "draft",
        key: "D",
        group: Group::Draft,
        label: "new draft",
        hint: "new draft",
        describe: |_| "Register a new quote draft".into(),
        applies: always,
        run: |ui| open_form(ui, Some(actions::new_draft_form())),
    },
    Command {
        name: "promote",
        key: "P",
        group: Group::Draft,
        label: "promote",
        hint: "promote",
        describe: |s| match s.draft() {
            Some(d) => format!("Turn quote draft {} into an order", d.slug),
            None => "Turn the selected quote draft into an order".into(),
        },
        applies: quote_draft,
        run: |ui| {
            let f = ui
                .subject()
                .draft()
                .map(|d| actions::new_order_form(Some(d)));
            open_form(ui, f)
        },
    },
    Command {
        name: "theme",
        key: "T",
        group: Group::Global,
        label: "theme",
        hint: "theme",
        describe: |_| "Pick a theme; auto follows the terminal".into(),
        applies: always,
        run: |_| Outcome::OpenPicker(None),
    },
    Command {
        name: "settings",
        key: ",",
        group: Group::Global,
        label: "settings",
        hint: "settings",
        describe: |_| "Open Settings".into(),
        applies: always,
        run: |_| Outcome::OpenSettings,
    },
    Command {
        name: "refresh",
        key: "r",
        group: Group::Global,
        label: "refresh",
        hint: "refresh",
        describe: |_| "Reload the data now".into(),
        applies: always,
        run: |_| Outcome::Refresh,
    },
    Command {
        name: "mouse",
        key: "M",
        group: Group::Global,
        label: "mouse on/off",
        hint: "mouse",
        describe: |_| "Turn mouse capture on or off, for text selection".into(),
        applies: always,
        run: |_| Outcome::ToggleMouse,
    },
    Command {
        name: "help",
        key: "?",
        group: Group::Global,
        label: "shortcuts",
        hint: "shortcuts",
        describe: |_| "Show the keyboard shortcuts".into(),
        applies: always,
        run: |ui| {
            ui.focus = Focus::Panel(Panel::Shortcuts);
            Outcome::None
        },
    },
    Command {
        name: "quit",
        key: "q",
        group: Group::Global,
        label: "quit",
        hint: "quit",
        describe: |_| "Quit gig".into(),
        applies: always,
        run: |_| Outcome::Quit,
    },
];

pub fn by_name(name: &str) -> Option<&'static Command> {
    ALL.iter().find(|c| c.name == name)
}

pub fn by_key(c: char) -> Option<&'static Command> {
    ALL.iter().find(|cmd| {
        let mut k = cmd.key.chars();
        k.next() == Some(c) && k.next().is_none()
    })
}

// A command that does not apply says why in an amber line and does
// nothing else; gig-core still refuses whatever slips past this check.
pub fn invoke(ui: &mut UiState, cmd: &'static Command) -> Outcome {
    if let Err(why) = cmd.applies(ui.subject()) {
        ui.result = Some(ResultLine::warning(format!("/{} {why}", cmd.name)));
        return Outcome::None;
    }
    (cmd.run)(ui)
}

pub fn hint(name: &str, s: Subject) -> Option<(&'static str, &'static str)> {
    let c = by_name(name)?;
    c.applies(s).ok()?;
    Some((c.key, c.hint))
}

#[derive(Debug, Clone)]
pub struct Item {
    pub cmd: &'static Command,
    pub description: String,
    pub positions: Vec<usize>,
    pub applies: Result<(), &'static str>,
}

// Any name match outranks every description match.
const NAME: i32 = 10_000;
const EXACT: i32 = 10_000;

// The menu for `query` (the text after `/`): name matches by score, then
// description matches; equal scores put the commands that apply first,
// then keep the registry order, so a bare `/` lists what can be done now.
pub fn menu(query: &str, s: Subject) -> Vec<Item> {
    let q = query.trim();
    let mut ranked: Vec<(i32, usize, Item)> = ALL
        .iter()
        .enumerate()
        .filter_map(|(i, cmd)| {
            let description = cmd.describe(s);
            // The target's slug is not what the command does; matching it
            // would list every command for a query that hits the slug.
            let words = match s.slug() {
                "" => description.clone(),
                slug => description.replace(slug, " "),
            };
            let (score, positions) = match fuzzy::score(q, cmd.name) {
                Some(m) => {
                    let exact = if q.eq_ignore_ascii_case(cmd.name) {
                        EXACT
                    } else {
                        0
                    };
                    (NAME + exact + m.score, m.positions)
                }
                None => (fuzzy::word_prefix(q, &words)?.score, Vec::new()),
            };
            let item = Item {
                cmd,
                description,
                positions,
                applies: cmd.applies(s),
            };
            Some((score, i, item))
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.2.applies.is_err().cmp(&b.2.applies.is_err()))
            .then(a.1.cmp(&b.1))
    });
    ranked.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tests::{draft, sample_snapshot};
    use gig_core::models::{Package, PackageKind, PackageStatus};

    fn names(items: &[Item]) -> Vec<&'static str> {
        items.iter().map(|i| i.cmd.name).collect()
    }

    #[test]
    fn the_registry_has_every_row_of_spec_section_5_once() {
        let want = [
            ("s", "start"),
            ("p", "paid"),
            ("$", "price"),
            ("c", "change"),
            ("n", "note"),
            ("k", "score"),
            ("x", "cancel"),
            ("A", "archive"),
            ("u", "upload"),
            ("m", "sent"),
            ("U", "artifact"),
            ("e", "edit"),
            ("y", "copy"),
            ("N", "new"),
            ("D", "draft"),
            ("P", "promote"),
            ("T", "theme"),
            (",", "settings"),
            ("r", "refresh"),
            ("M", "mouse"),
            ("?", "help"),
            ("q", "quit"),
        ];
        let got: Vec<(&str, &str)> = ALL.iter().map(|c| (c.key, c.name)).collect();
        assert_eq!(got, want);
        for (k, n) in want {
            let c = k.chars().next().unwrap();
            assert_eq!(by_key(c).map(|c| c.name), Some(n));
            assert_eq!(by_name(n).map(|c| c.key), Some(k));
        }
        assert!(by_key('z').is_none() && by_key('1').is_none() && by_key('f').is_none());
    }

    fn package(status: PackageStatus) -> Package {
        Package {
            id: 1,
            order_id: 1,
            package_id: "o1-v1".into(),
            kind: PackageKind::Full,
            dir: String::new(),
            manifest_path: String::new(),
            zip_path: String::new(),
            zip_sha256: None,
            file_count: Some(3),
            status,
            checked_at: None,
            sent_at: None,
            channel: None,
            uploader: None,
            remote_url: None,
            short_url: None,
            expires_at: None,
            created_at: "2026-09-01T00:00:00Z".into(),
            updated_at: "2026-09-01T00:00:00Z".into(),
        }
    }

    // The commands that apply, for each order status and the other
    // subjects: the table of TUI-SPEC section 5.
    #[test]
    fn availability_per_order_state() {
        use OrderStatus::*;
        let snap = sample_snapshot("2026-09-29");
        let row_of = |status: OrderStatus| {
            snap.orders
                .iter()
                .find(|r| r.order.status == status)
                .unwrap()
                .clone()
        };
        let applying = |s: Subject| -> Vec<&'static str> {
            ALL.iter()
                .filter(|c| c.applies(s).is_ok())
                .map(|c| c.name)
                .collect()
        };
        let global = [
            "new", "draft", "theme", "settings", "refresh", "mouse", "help", "quit",
        ];
        let with = |extra: &[&'static str]| -> Vec<&'static str> {
            let mut v: Vec<&str> = ALL
                .iter()
                .map(|c| c.name)
                .filter(|n| extra.contains(n) || global.contains(n))
                .collect();
            v.dedup();
            v
        };
        let table: [(OrderStatus, &[&str]); 6] = [
            (
                Queued,
                &["start", "price", "change", "note", "cancel", "artifact"],
            ),
            (
                InProgress,
                &["price", "change", "note", "cancel", "artifact"],
            ),
            (
                Delivered,
                &["start", "paid", "price", "change", "note", "artifact"],
            ),
            (
                Paid,
                &["price", "change", "note", "score", "archive", "artifact"],
            ),
            (Archived, &["price", "note", "score"]),
            (Cancelled, &["price", "note", "archive"]),
        ];
        for (status, extra) in table {
            let r = row_of(status);
            assert_eq!(applying(Subject::Order(&r)), with(extra), "{status}");
        }
        // A checked package adds upload and sent; a sent one with a link
        // adds copy.
        let mut r = row_of(InProgress);
        r.packages = vec![package(PackageStatus::Checked)];
        assert_eq!(
            applying(Subject::Order(&r)),
            with(&["price", "change", "note", "cancel", "upload", "sent", "artifact"])
        );
        let mut sent = package(PackageStatus::Sent);
        sent.short_url = Some("https://go.test/x".into());
        r.packages = vec![sent];
        assert!(applying(Subject::Order(&r)).contains(&"copy"));
        assert!(!applying(Subject::Order(&r)).contains(&"upload"));
        // JOB.md needs a project directory and the file in it.
        let dir = tempfile::TempDir::new().unwrap();
        r.order.dev_path = Some(dir.path().display().to_string());
        assert_eq!(
            by_name("edit").unwrap().applies(Subject::Order(&r)),
            Err("needs .gig/JOB.md")
        );
        std::fs::create_dir_all(dir.path().join(".gig")).unwrap();
        std::fs::write(dir.path().join(".gig/JOB.md"), "# x\n").unwrap();
        assert!(applying(Subject::Order(&r)).contains(&"edit"));
        // A quote draft takes promote and the global commands; nothing at
        // all takes only the global ones.
        let d = draft(21, "dr-a", "2026-09-10T00:00:00Z");
        assert_eq!(applying(Subject::Draft(&d)), with(&["promote"]));
        assert_eq!(applying(Subject::None), with(&[]));
    }

    #[test]
    fn reasons_say_what_is_needed() {
        let snap = sample_snapshot("2026-09-29");
        let queued = snap.order(1).unwrap();
        let why = |name: &str, s: Subject| by_name(name).unwrap().applies(s).unwrap_err();
        assert_eq!(
            why("paid", Subject::Order(queued)),
            "needs a delivered order"
        );
        assert_eq!(
            why("upload", Subject::Order(queued)),
            "needs a checked package"
        );
        assert_eq!(
            why("copy", Subject::Order(queued)),
            "needs a link; the order has none"
        );
        assert_eq!(
            why("edit", Subject::Order(queued)),
            "needs a project directory"
        );
        assert_eq!(
            why("promote", Subject::Order(queued)),
            "needs a quote draft"
        );
        assert_eq!(why("paid", Subject::None), "needs an order");
        let d = draft(21, "dr-a", "2026-09-10T00:00:00Z");
        assert_eq!(why("note", Subject::Draft(&d)), "needs an order");
    }

    #[test]
    fn descriptions_name_their_target() {
        let snap = sample_snapshot("2026-09-29");
        let delivered = Subject::Order(snap.order(7).unwrap());
        let paid = by_name("paid").unwrap();
        assert_eq!(paid.describe(delivered), "Record a payment for o7");
        assert_eq!(
            paid.describe(Subject::None),
            "Record a payment for the selected order"
        );
        let start = by_name("start").unwrap();
        assert_eq!(start.describe(delivered), "Start a revision of o7");
        assert_eq!(
            start.describe(Subject::Order(snap.order(1).unwrap())),
            "Start work on o1"
        );
        let d = draft(21, "dr-a", "2026-09-10T00:00:00Z");
        assert_eq!(
            by_name("promote").unwrap().describe(Subject::Draft(&d)),
            "Turn quote draft dr-a into an order"
        );
    }

    #[test]
    fn fuzzy_ranking_table() {
        let snap = sample_snapshot("2026-09-29");
        let delivered = Subject::Order(snap.order(7).unwrap());
        let top = |q: &str, n: usize| -> Vec<&'static str> {
            names(&menu(q, delivered)).into_iter().take(n).collect()
        };
        // Query -> the first rows of the menu, best first.
        let table: &[(&str, &[&str])] = &[
            // Name prefixes first; among equal scores the commands that
            // apply to a delivered order lead.
            ("p", &["paid", "price", "promote"]),
            ("pa", &["paid"]),
            ("up", &["upload"]),
            // Both are prefixes; only artifact applies to a delivered order.
            ("ar", &["artifact", "archive"]),
            ("s", &["start", "settings", "score", "sent"]),
            // An exact name beats a longer name it is the prefix of.
            ("note", &["note"]),
            ("sent", &["sent"]),
            // Scattered letters still find a name.
            ("nte", &["note"]),
            ("ud", &["upload"]),
            // No name matches: descriptions, word starts first.
            ("record", &["paid", "change", "score", "sent"]),
            ("link", &["copy"]),
            ("revision", &["start"]),
        ];
        for (q, want) in table {
            assert_eq!(top(q, want.len()), *want, "/{q}");
        }
        assert!(menu("zzz", delivered).is_empty());
        // A description matches where a word starts with the query, so
        // letters scattered over words (`P`ick `a` theme) list nothing.
        let pa = names(&menu("pa", delivered));
        assert!(!pa.contains(&"theme"), "{pa:?}");
        assert_eq!(pa, ["paid", "upload", "sent"], "package starts a word");
        assert!(menu("ecord", delivered).is_empty(), "inside a word");
        // The target's slug is not the command's words: a query that only
        // hits a word of the slug lists nothing extra.
        let mut r = snap.order(7).unwrap().clone();
        r.order.slug = "lake-sediment-paper-opt".into();
        let slugged = names(&menu("pa", Subject::Order(&r)));
        assert_eq!(slugged, ["paid", "upload", "sent"], "{slugged:?}");
        assert!(menu("sediment", Subject::Order(&r)).is_empty());
        assert_eq!(names(&menu("a payment", delivered)), ["paid"]);
        // Matched letters of the name are reported for bold drawing.
        let up = &menu("ud", delivered)[0];
        assert_eq!(up.positions, [0, 5]);
        assert!(menu("record", delivered)[0].positions.is_empty());
    }

    #[test]
    fn a_bare_slash_lists_what_applies_first_in_registry_order() {
        let snap = sample_snapshot("2026-09-29");
        let queued = Subject::Order(snap.order(1).unwrap());
        let items = menu("", queued);
        assert_eq!(items.len(), ALL.len());
        let first_dim = items.iter().position(|i| i.applies.is_err()).unwrap();
        assert!(items[first_dim..].iter().all(|i| i.applies.is_err()));
        assert_eq!(
            names(&items[..6]),
            ["start", "price", "change", "note", "cancel", "artifact"]
        );
        assert_eq!(items[first_dim].cmd.name, "paid");
        assert_eq!(items[first_dim].applies, Err("needs a delivered order"));
    }
}
