// Uploads on the worker thread (TUI-SPEC section 6) against gig-core in a
// temp home: a Folder Copy into a real directory while the dashboard keeps
// taking keys and writing through its own connection, then the package
// sent and the result line; a refused copy; a panicking uploader;
// quitting while one runs.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gig_core::config::{Config, Folder, Paths, Tui};
use gig_core::db;
use gig_core::delivery::{uploader_by_name, UploadOpts, UploadResult, Uploader};
use gig_core::models::{Channel, OrderStatus, PackageKind, PackageStatus, ProjectType};
use gig_core::repo::{orders as repo_orders, packages as repo_packages};
use gig_core::services::{orders, packages, Ctx};
use gig_tui::actions::{self, Effect};
use gig_tui::app::{App, Outcome};
use gig_tui::dock::ResultKind;
use gig_tui::theme::{Appearance, ColorMode, Theme};
use gig_tui::themes::Catalog;
use gig_tui::upload::UploadJob;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

// The Folder Copy into `<root>/vm` is the configured default, so it is
// option 1 of the uploader dialog.
fn app_in(root: &Path) -> App {
    let paths = Paths::under_root(root);
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.general.dev_root = root.join("dev");
    config.general.archive_root = root.join("archive");
    config.general.drafts_dir = PathBuf::new();
    std::fs::create_dir_all(&config.general.dev_root).unwrap();
    std::fs::create_dir_all(root.join("vm")).unwrap();
    config.delivery.uploader = "folder:vm".into();
    config.delivery.folder.insert(
        "vm".into(),
        Folder {
            path: root.join("vm"),
        },
    );
    let conn = db::open(&paths.db_file).unwrap();
    let catalog = Catalog::load(&paths.themes_dir());
    let ctx = Ctx {
        paths,
        config,
        conn,
    };
    let mut app = App::new(
        ctx,
        &Tui::default(),
        Theme::DARK,
        catalog,
        ColorMode::TrueColor,
        Appearance::Dark,
    );
    app.refresh();
    app
}

fn checked_package(app: &mut App, slug: &str) -> (i64, String) {
    let created = orders::new(
        &app.ctx,
        &orders::NewOrderInput {
            slug,
            title: "Title",
            price_minor: Some(50_000),
            currency: None,
            cut_ratio: None,
            project_type: ProjectType::Tool,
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
    orders::start(&app.ctx, Some(slug)).unwrap();
    let dev = PathBuf::from(created.order.dev_path.unwrap());
    let pkg = format!("{slug}-v1");
    let dir = dev.join("delivery").join(&pkg);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manual.pdf"), "pdf bytes").unwrap();
    packages::build_package(&app.ctx, Some(slug), &pkg, PackageKind::Full, true, &[]).unwrap();
    app.refresh();
    app.ui.selected = Some(created.order.id);
    (created.order.id, pkg)
}

// As the event loop routes a key, minus the terminal: an upload comes back
// to the caller, which hands in an uploader it can hold back.
fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Option<Outcome> {
    let outcome = app.ui.handle_key(KeyEvent::new(code, mods));
    match app.settle(outcome)? {
        Outcome::Act(Effect::Call(action)) => {
            actions::perform(&app.ctx, &mut app.ui, &action);
            app.refresh();
            None
        }
        Outcome::Act(Effect::None) => None,
        other => Some(other),
    }
}

fn press(app: &mut App, c: char) -> Option<Outcome> {
    key(app, KeyCode::Char(c), KeyModifiers::NONE)
}

fn upload_job(out: Option<Outcome>) -> UploadJob {
    match out {
        Some(Outcome::Act(Effect::Upload(job))) => job,
        other => panic!("an upload, got {other:?}"),
    }
}

// The progress callback reports, then waits here until `open`, so the
// test is not bound to timing.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }

    fn wait(&self) {
        let (open, cv) = &*self.0;
        let guard = open.lock().unwrap();
        let (_g, timeout) = cv
            .wait_timeout_while(guard, Duration::from_secs(10), |o| !*o)
            .unwrap();
        assert!(!timeout.timed_out(), "the test never opened the gate");
    }
}

struct Gated {
    inner: Box<dyn Uploader>,
    gate: Gate,
}

impl Uploader for Gated {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn upload(&self, local: &Path, opts: &UploadOpts) -> gig_core::Result<UploadResult> {
        let report = opts.progress.clone();
        let gate = self.gate.clone();
        let mut opts = opts.clone();
        opts.progress = Some(Arc::new(move |sent, total| {
            if let Some(p) = &report {
                p(sent, total);
            }
            gate.wait();
        }));
        self.inner.upload(local, &opts)
    }
}

// As the event loop does at each spinner frame.
fn poll_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        app.poll_upload();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn package_status(app: &App, id: i64, pkg: &str) -> PackageStatus {
    repo_packages::find(&app.ctx.conn, id, pkg)
        .unwrap()
        .unwrap()
        .status
}

fn screen(app: &App) -> String {
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    app.draw_on(&mut term).unwrap();
    let buf = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_folder_copy_runs_on_the_worker_while_the_dashboard_takes_keys() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-copy");

    press(&mut app, 'u');
    press(&mut app, '1');
    let labels: Vec<String> = app
        .ui
        .dialog
        .as_ref()
        .expect("the uploader dialog")
        .choices
        .iter()
        .map(|c| c.label.clone())
        .collect();
    // baidupcs joins them when its binary is on this machine's PATH.
    assert_eq!(labels[0], "Copy into folder:vm");
    assert_eq!(labels.last().map(String::as_str), Some("No"));
    let job = upload_job(press(&mut app, '1'));
    assert_eq!(job.uploader, "folder:vm");

    let gate = Gate::default();
    let inner = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(
        job,
        Box::new(Gated {
            inner,
            gate: gate.clone(),
        }),
    );
    // The copy reports its bytes, then holds inside the uploader: the
    // package is not sent yet.
    poll_until(&mut app, "the first report", |a| {
        a.ui.upload.as_ref().is_some_and(|r| r.total > 0)
    });
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Checked);
    let shown = screen(&app);
    assert!(
        shown.contains("Copying tk-copy-v1 into folder:vm\u{2026} ("),
        "{shown}"
    );

    // Keys go on working meanwhile: the list moves, the menu opens and
    // closes, and a note is written through the UI thread's own
    // connection while the worker holds its own.
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Up, KeyModifiers::NONE);
    press(&mut app, '/');
    assert!(app.ui.menu_items().len() > 1);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, 'n');
    for c in "client asked for the PDF too".chars() {
        press(&mut app, c);
    }
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    let r = app.ui.result.take().expect("the note's result line");
    assert_eq!(r.kind, ResultKind::Done, "{}", r.text);
    assert!(repo_orders::resolve(&app.ctx.conn, "tk-copy")
        .unwrap()
        .notes
        .contains("client asked for the PDF too"));
    // A second upload is refused; quitting asks, and Esc waits.
    press(&mut app, 'U');
    let r = app.ui.result.take().expect("a refusal");
    assert_eq!(r.kind, ResultKind::Refused);
    assert_eq!(r.text, "one upload at a time: tk-copy-v1 has not finished");
    assert_eq!(app.ui.form, None);
    assert_eq!(press(&mut app, 'q'), None);
    assert!(app.ui.dialog.as_ref().is_some_and(|d| d.quits()));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.ui.dialog, None);
    assert!(app.ui.upload.is_some(), "still running");

    gate.open();
    poll_until(&mut app, "the result", |a| a.ui.upload.is_none());
    let o = repo_orders::resolve(&app.ctx.conn, "tk-copy").unwrap();
    assert_eq!(o.status, OrderStatus::Delivered);
    let p = repo_packages::find(&app.ctx.conn, id, &pkg)
        .unwrap()
        .unwrap();
    assert_eq!(p.status, PackageStatus::Sent);
    assert_eq!(p.channel, Some(Channel::Folder));
    let copy =
        std::fs::canonicalize(dir.path().join("vm/tk-copy").join(format!("{pkg}.zip"))).unwrap();
    assert_eq!(p.remote_url.as_deref(), Some(copy.to_str().unwrap()));
    // The result line names the copy and its place in the share; a Folder
    // Copy has no link, so nothing was copied to a clipboard.
    let r = app.ui.result.clone().expect("the result line");
    assert_eq!(r.kind, ResultKind::Done, "{}", r.text);
    assert_eq!(
        r.text,
        format!("copied {pkg} into folder:vm \u{b7} order delivered \u{b7} tk-copy/{pkg}.zip")
    );
    assert_eq!(r.link, None);
    // The snapshot was refreshed: the row shows the delivered order.
    let row = app.ui.data.order(id).unwrap();
    assert_eq!(row.order.status, OrderStatus::Delivered);
    assert!(!screen(&app).contains("Copying"));
}

// CONTEXT.md: a Folder Copy has no link. Its record holds the copy's
// path as `remote_url`, which `y` and `/copy` must not take for one.
#[test]
fn y_and_copy_say_a_folder_copy_has_no_link() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-nolink");
    press(&mut app, 'u');
    press(&mut app, '1');
    let job = upload_job(press(&mut app, '1'));
    let uploader = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(job, uploader);
    poll_until(&mut app, "the copy", |a| a.ui.upload.is_none());
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Sent);
    app.ui.result = None;
    let row = app.ui.data.order(id).unwrap();
    assert!(row.packages[0].remote_url.is_some(), "the copy's path");
    assert_eq!(actions::latest_link(row), None);
    for keys in [
        vec![KeyCode::Char('y')],
        "/copy\n"
            .chars()
            .map(|c| match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            })
            .collect(),
    ] {
        for k in keys {
            assert_eq!(
                key(&mut app, k, KeyModifiers::NONE),
                None,
                "nothing to copy"
            );
        }
        let r = app.ui.result.take().expect("a result line");
        assert_eq!(r.kind, ResultKind::Warning);
        assert_eq!(r.text, "/copy needs a link; the order has none");
        assert_eq!(r.link, None);
    }
}

// Detail (TUI-SPEC 3.2): Enter on a checked package offers the upload, the
// same flow as `u`; after the Folder Copy the package has a path and no
// link, so it is no longer an item to copy and its dialog says so.
#[test]
fn a_package_in_detail_uploads_like_u_and_a_folder_copy_offers_no_link() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-detail-up");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.ui.detail_open);
    assert_eq!(
        app.ui.detail_items(),
        [gig_tui::views::detail::Item::Package(pkg.clone())]
    );
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let labels: Vec<String> = app
        .ui
        .dialog
        .as_ref()
        .unwrap()
        .choices
        .iter()
        .map(|c| c.label.clone())
        .collect();
    assert_eq!(labels, ["Upload", "Mark sent by hand", "No"]);
    // 1 checks the package and offers the uploaders, as `u` then `1` do.
    press(&mut app, '1');
    let d = app.ui.dialog.clone().expect("the uploader dialog");
    assert_eq!(d.title, "Upload a package");
    let job = upload_job(press(&mut app, '1'));
    let uploader = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(job, uploader);
    poll_until(&mut app, "the copy", |a| a.ui.upload.is_none());
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Sent);
    assert!(app.ui.detail_open, "Detail stays open through the upload");
    // The copy's path shows, not as a link; its dialog has only OK.
    assert_eq!(
        app.ui.detail_items(),
        [gig_tui::views::detail::Item::Package(pkg.clone())]
    );
    let shown = screen(&app);
    assert!(shown.contains("folder"), "{shown}");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let d = app.ui.dialog.clone().unwrap();
    assert_eq!(d.question, "A Folder Copy has no link.");
    let labels: Vec<&str> = d.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["OK"]);
}

#[test]
fn a_refused_copy_comes_back_over_the_channel_in_red() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-taken");
    // The share already holds a file of that name: a Folder Copy never
    // overwrites one.
    let taken = dir.path().join("vm/tk-taken");
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join(format!("{pkg}.zip")), "older").unwrap();
    press(&mut app, 'u');
    press(&mut app, '1');
    let job = upload_job(press(&mut app, '1'));
    let uploader = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(job, uploader);
    poll_until(&mut app, "the refusal", |a| a.ui.upload.is_none());
    let r = app.ui.result.clone().expect("a result line");
    assert_eq!(r.kind, ResultKind::Refused);
    assert!(r.text.starts_with("upload: "), "{}", r.text);
    assert!(
        r.text.contains("already exists; not overwritten"),
        "{}",
        r.text
    );
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Checked);
    assert_eq!(
        std::fs::read_to_string(taken.join(format!("{pkg}.zip"))).unwrap(),
        "older"
    );
    // The dashboard takes the next upload.
    press(&mut app, 'u');
    assert!(app.ui.dialog.is_some(), "{:?}", app.ui.result);
}

#[test]
fn quitting_anyway_leaves_the_package_unsent() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-quit");
    press(&mut app, 'u');
    press(&mut app, '1');
    let job = upload_job(press(&mut app, '1'));
    let gate = Gate::default();
    let inner = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(
        job,
        Box::new(Gated {
            inner,
            gate: gate.clone(),
        }),
    );
    let ctrl_c = key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(ctrl_c, None, "asks instead of quitting");
    assert_eq!(press(&mut app, '2'), Some(Outcome::QuitAnyway));
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Checked);
    // The worker outlives the dashboard only until the process ends; let
    // it finish here so the temp home can go.
    gate.open();
    poll_until(&mut app, "the worker", |a| a.ui.upload.is_none());
}

struct Panics;

impl Uploader for Panics {
    fn name(&self) -> &str {
        "folder:vm"
    }

    fn upload(&self, _: &Path, _: &UploadOpts) -> gig_core::Result<UploadResult> {
        panic!("uploader bug");
    }
}

#[test]
fn a_panicking_uploader_is_a_failed_upload_and_the_dashboard_runs_on() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, "tk-panic");
    press(&mut app, 'u');
    press(&mut app, '1');
    let job = upload_job(press(&mut app, '1'));
    app.start_upload(job, Box::new(Panics));
    poll_until(&mut app, "the failure", |a| a.ui.upload.is_none());
    let r = app.ui.result.clone().expect("a result line");
    assert_eq!(r.kind, ResultKind::Refused);
    assert_eq!(
        r.text,
        "upload: upload failed: upload worker panicked: uploader bug"
    );
    assert_eq!(package_status(&app, id, &pkg), PackageStatus::Checked);
    press(&mut app, 'u');
    assert!(app.ui.dialog.is_some(), "{:?}", app.ui.result);
}

// The order changes while its package is uploading (here through gig-core
// as the CLI or an agent would; the dashboard refuses it for the order on
// the worker): the upload's end must not undo the change.
fn upload_then(slug: &str, during: impl FnOnce(&mut App)) -> (App, TempDir, i64, String) {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path());
    let (id, pkg) = checked_package(&mut app, slug);
    press(&mut app, 'u');
    press(&mut app, '1');
    let job = upload_job(press(&mut app, '1'));
    let gate = Gate::default();
    let inner = uploader_by_name(&app.ctx.config, &app.ctx.paths, &job.uploader).unwrap();
    app.start_upload(
        job,
        Box::new(Gated {
            inner,
            gate: gate.clone(),
        }),
    );
    poll_until(&mut app, "the first report", |a| {
        a.ui.upload.as_ref().is_some_and(|r| r.total > 0)
    });
    during(&mut app);
    gate.open();
    poll_until(&mut app, "the result", |a| a.ui.upload.is_none());
    (app, dir, id, pkg)
}

#[test]
fn a_cancel_during_the_upload_stays_cancelled() {
    let (app, _dir, _, _) = upload_then("tk-gone", |app| {
        orders::cancel(&app.ctx, Some("tk-gone"), "client withdrew", true).unwrap();
    });
    let o = repo_orders::resolve(&app.ctx.conn, "tk-gone").unwrap();
    assert_eq!(o.status, OrderStatus::Cancelled);
    assert_eq!(o.delivered_at, None);
}

#[test]
fn a_payment_during_a_redelivery_stays_paid() {
    let (app, _dir, _, _) = upload_then("tk-repay", |app| {
        let id = repo_orders::resolve(&app.ctx.conn, "tk-repay").unwrap().id;
        repo_orders::set_status(&app.ctx.conn, id, OrderStatus::Delivered).unwrap();
        orders::paid(&app.ctx, Some("tk-repay"), None, None, None, None).unwrap();
    });
    let o = repo_orders::resolve(&app.ctx.conn, "tk-repay").unwrap();
    assert_eq!(o.status, OrderStatus::Paid);
    assert!(
        o.notes.contains("warranty revision: tk-repay-v1"),
        "{}",
        o.notes
    );
}

#[test]
fn a_send_by_hand_during_the_upload_is_kept() {
    let (app, _dir, id, pkg) = upload_then("tk-hand", |app| {
        packages::sent(
            &app.ctx,
            Some("tk-hand"),
            "tk-hand-v1",
            Channel::Phone,
            None,
            true,
        )
        .unwrap();
    });
    let p = repo_packages::find(&app.ctx.conn, id, &pkg)
        .unwrap()
        .unwrap();
    assert_eq!(p.channel, Some(Channel::Phone));
    let r = app.ui.result.clone().expect("the result line");
    assert_eq!(r.kind, ResultKind::Warning, "{}", r.text);
    assert!(
        r.full_text()
            .contains("recorded as sent by phone meanwhile"),
        "{}",
        r.full_text()
    );
}

#[test]
fn lifecycle_commands_wait_for_the_orders_upload() {
    let (_app, _dir, _, _) = upload_then("tk-wait", |app| {
        let refused = |app: &mut App, c: char| {
            app.ui.result = None;
            press(app, c);
            let r = app
                .ui
                .result
                .take()
                .unwrap_or_else(|| panic!("{c} refused"));
            assert_eq!(r.kind, ResultKind::Refused, "{c}: {}", r.text);
            assert_eq!(
                r.text, "tk-wait-v1 is uploading; wait for it to finish",
                "{c}"
            );
            assert_eq!(app.ui.dialog, None, "{c}");
            assert_eq!(app.ui.form, None, "{c}");
        };
        refused(app, 'x');
        refused(app, 'm');
        // A re-delivery: the order is delivered while its package goes out.
        let id = repo_orders::resolve(&app.ctx.conn, "tk-wait").unwrap().id;
        repo_orders::set_status(&app.ctx.conn, id, OrderStatus::Delivered).unwrap();
        app.refresh();
        refused(app, 'p');
        refused(app, 's');
        let o = repo_orders::resolve(&app.ctx.conn, "tk-wait").unwrap();
        assert_eq!(o.status, OrderStatus::Delivered);
    });
}
