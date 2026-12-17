//! Mouse support against a temporary gig home (TUI-SPEC 8.2): events go
//! through the app after a frame is drawn on a `TestBackend`, and the
//! outcomes that need no terminal are carried out.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use gig_core::config::{Config, Paths, Tui};
use gig_core::db;
use gig_core::services::Ctx;
use gig_tui::app::{App, Outcome, View};
use gig_tui::dock::{Focus, InputMode};
use gig_tui::theme::{Appearance, ColorMode};
use gig_tui::themes::Catalog;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::Path;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const W: u16 = 120;
const H: u16 = 36;

fn app_in(dir: &Path, settings: &Tui) -> App {
    let appearance = Appearance::Dark;
    let paths = Paths::under_root(dir);
    paths.ensure_dirs().unwrap();
    let conn = db::open(&paths.db_file).unwrap();
    let mut config = Config::load(&paths.config_file).unwrap();
    // Project directories go under the temp home, never the real dev root.
    config.general.dev_root = dir.join("dev");
    config.general.archive_root = dir.join("archive");
    config.general.drafts_dir = dir.join("drafts");
    std::fs::create_dir_all(&config.general.dev_root).unwrap();
    let catalog = Catalog::load(&paths.themes_dir());
    let (theme, _) = catalog.pick(gig_tui::theme_name(settings, appearance));
    let ctx = Ctx {
        paths,
        config,
        conn,
    };
    let mut app = App::new(
        ctx,
        settings,
        theme,
        catalog,
        ColorMode::TrueColor,
        appearance,
    );
    app.refresh();
    app
}

/// Draw a frame, returning the screen as text rows.
fn draw(app: &App) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(W, H)).unwrap();
    app.draw_on(&mut term).unwrap();
    let buf = term.backend().buffer().clone();
    (0..H)
        .map(|y| (0..W).map(|x| buf[(x, y)].symbol().to_string()).collect())
        .collect()
}

/// Cell of `needle` on the screen (ASCII, one symbol per cell).
fn find(screen: &[String], needle: &str) -> (u16, u16) {
    screen
        .iter()
        .enumerate()
        .find_map(|(y, row)| row.find(needle).map(|x| (x as u16, y as u16)))
        .unwrap_or_else(|| panic!("{needle:?} not on screen:\n{}", screen.join("\n")))
}

/// Draw, click `needle`, then settle what needs no terminal.
fn click(app: &mut App, needle: &str, now: Instant) -> Option<Outcome> {
    let (x, y) = find(&draw(app), needle);
    let ev = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    };
    let outcome = app.ui.handle_mouse(ev, now);
    app.settle(outcome)
}

fn press(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Option<Outcome> {
    let outcome = app.ui.handle_key(KeyEvent::new(code, mods));
    app.settle(outcome)
}

#[test]
fn m_and_the_settings_row_turn_the_mouse_on_and_off() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    assert!(app.running.mouse, "on by default");

    // `M`: this session only, with a toast; config.toml is not written.
    assert_eq!(
        press(&mut app, KeyCode::Char('M'), KeyModifiers::SHIFT),
        None
    );
    assert!(!app.running.mouse);
    assert!(!gig_tui::terminal::mouse());
    let toast = app.ui.result.clone().unwrap().text;
    assert!(toast.starts_with("mouse off"), "{toast}");
    assert!(!app.ctx.paths.config_file.exists());
    // A refusal still on the line does not hide the confirmation.
    app.ui.result = Some(gig_tui::dock::ResultLine::refused(
        "/paid needs a delivered order",
    ));
    press(&mut app, KeyCode::Char('M'), KeyModifiers::SHIFT);
    assert!(app.running.mouse);
    assert!(gig_tui::terminal::mouse());
    assert_eq!(app.ui.result.clone().unwrap().text, "mouse on");

    // Settings: a double-click on the `tui.mouse` row flips it, writes the
    // file and applies it to the running dashboard.
    press(&mut app, KeyCode::Char(','), KeyModifiers::NONE);
    let t0 = Instant::now();
    assert_eq!(click(&mut app, "tui.mouse", t0), None);
    assert_eq!(
        click(&mut app, "tui.mouse", t0 + Duration::from_millis(150)),
        None
    );
    assert!(!app.running.mouse);
    assert!(!gig_tui::terminal::mouse());
    let file = std::fs::read_to_string(&app.ctx.paths.config_file).unwrap();
    assert!(file.contains("mouse = false"), "{file}");
    assert_eq!(
        app.ui.result.clone().unwrap().text,
        "saved tui.mouse = false"
    );
}

#[test]
fn the_status_line_switches_views_and_the_input_box_takes_a_command() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    let t0 = Instant::now();
    let second = Duration::from_secs(1);
    // The view indicator on the status line is Tab: Orders, Money,
    // History, and round again.
    click(&mut app, "tab to switch", t0);
    assert_eq!(app.ui.view, View::Money);
    click(&mut app, "tab to switch", t0 + second);
    assert_eq!(app.ui.view, View::History);
    click(&mut app, "tab to switch", t0 + second * 2);
    assert_eq!(app.ui.view, View::Orders);
    // A click on the box focuses it to filter; `/new` opens the new order
    // form, as `N` does.
    click(&mut app, "/ commands", t0);
    assert_eq!(app.ui.focus, Focus::Input(InputMode::Filter));
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    for c in "/new".chars() {
        press(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    let outcome = app
        .ui
        .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.settle(outcome), None);
    assert!(app.ui.form.is_some());
    // The form docks: a click in the dock's margin is still the dock, one
    // above it, in the body, discards the untouched form.
    draw(&app);
    let at = |row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let out = app.ui.handle_mouse(at(H - 2), t0);
    app.settle(out);
    assert!(app.ui.form.is_some());
    let out = app.ui.handle_mouse(at(3), t0 + second);
    assert!(matches!(app.settle(out), Some(Outcome::Act(_))));
    assert!(app.ui.form.is_none());
}

#[test]
fn m_with_settings_open_updates_the_mouse_row_at_once() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    press(&mut app, KeyCode::Char(','), KeyModifiers::NONE);
    press(&mut app, KeyCode::Char('M'), KeyModifiers::SHIFT);
    let screen = draw(&app);
    let (_, y) = find(&screen, "tui.mouse");
    let row = &screen[usize::from(y)];
    assert!(row.contains("this session no"), "{row}");
    press(&mut app, KeyCode::Char('M'), KeyModifiers::SHIFT);
    let screen = draw(&app);
    let (_, y) = find(&screen, "tui.mouse");
    assert!(!screen[usize::from(y)].contains("this session"));
}

#[test]
fn a_deleted_theme_file_in_use_is_reported() {
    let dir = TempDir::new().unwrap();
    let paths = Paths::under_root(dir.path());
    paths.ensure_dirs().unwrap();
    let themes = paths.themes_dir();
    std::fs::create_dir_all(&themes).unwrap();
    // A copy of a built-in, in use, then deleted.
    let (file, _) = gig_tui::themes::copy_builtin(&themes, "dracula").unwrap();
    let settings = Tui {
        theme: "dracula-copy".into(),
        ..Tui::default()
    };
    let mut app = app_in(dir.path(), &settings);
    assert_eq!(app.theme.name, "dracula-copy");
    std::fs::remove_file(&file).unwrap();
    press(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    let toast = app.ui.result.clone().expect("a toast").text;
    assert_eq!(
        toast,
        "theme dracula-copy file removed, keeping the colours loaded before"
    );
    // The picker keeps it as the current row instead of previewing another.
    press(&mut app, KeyCode::Char('T'), KeyModifiers::SHIFT);
    let p = app.ui.picker.as_ref().unwrap();
    assert_eq!(p.highlighted(), Some("dracula-copy"));
    assert_eq!(
        p.preview().map(|t| t.name.to_string()).as_deref(),
        Some("dracula-copy")
    );

    // A file shadowing a built-in: the built-in takes over.
    let dir = TempDir::new().unwrap();
    let paths = Paths::under_root(dir.path());
    paths.ensure_dirs().unwrap();
    let themes = paths.themes_dir();
    std::fs::create_dir_all(&themes).unwrap();
    let (copy, _) = gig_tui::themes::copy_builtin(&themes, "nord").unwrap();
    let text = std::fs::read_to_string(&copy).unwrap();
    let nord = themes.join("nord.toml");
    let red: Vec<&str> = text
        .lines()
        .map(|l| {
            if l.starts_with("accent ") {
                "accent = \"#ff0000\""
            } else {
                l
            }
        })
        .collect();
    std::fs::write(&nord, red.join("\n")).unwrap();
    std::fs::remove_file(&copy).unwrap();
    let settings = Tui {
        theme: "nord".into(),
        ..Tui::default()
    };
    let mut app = app_in(dir.path(), &settings);
    let shadowed = app.theme.clone();
    std::fs::remove_file(&nord).unwrap();
    press(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert_eq!(
        app.ui.result.clone().unwrap().text,
        "theme nord file removed, using the built-in"
    );
    assert_ne!(app.theme, shadowed);
    assert_eq!(app.theme.name, "nord");
}

// ---- the targets of the new views (TUI-SPEC section 9) ----

fn register(app: &mut App, slug: &str, title: &str) -> i64 {
    let created = gig_core::services::orders::new(
        &app.ctx,
        &gig_core::services::orders::NewOrderInput {
            slug,
            title,
            price_minor: Some(80_000),
            currency: None,
            cut_ratio: None,
            project_type: gig_core::models::ProjectType::Tool,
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
    app.refresh();
    created.order.id
}

// A click, then what the loop does with a gig-core call: run it and
// refresh, as `App::apply` does.
fn click_and_run(app: &mut App, needle: &str, now: Instant) -> Option<Outcome> {
    match click(app, needle, now) {
        Some(Outcome::Act(gig_tui::actions::Effect::Call(action))) => {
            gig_tui::actions::perform(&app.ctx, &mut app.ui, &action);
            app.refresh();
            None
        }
        other => other,
    }
}

#[test]
fn detail_items_focus_on_click_and_open_their_dialog_on_a_double_click() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    let id = register(&mut app, "tk-detail", "Detail clicks");
    gig_core::services::orders::start(&app.ctx, Some("tk-detail")).unwrap();
    let dev = std::path::PathBuf::from(
        gig_core::repo::orders::resolve(&app.ctx.conn, "tk-detail")
            .unwrap()
            .dev_path
            .unwrap(),
    );
    let pkg = dev.join("delivery/tk-detail-v1");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("manual.pdf"), "pdf bytes").unwrap();
    gig_core::services::packages::build_package(
        &app.ctx,
        Some("tk-detail"),
        "tk-detail-v1",
        gig_core::models::PackageKind::Full,
        true,
        &[],
    )
    .unwrap();
    app.refresh();
    app.ui.selected = Some(id);
    // A double-click on the row opens Detail.
    let t0 = Instant::now();
    click(&mut app, "tk-detail", t0);
    click(&mut app, "tk-detail", t0 + Duration::from_millis(100));
    assert!(app.ui.detail_open);
    // One click on the package focuses it; a second opens its dialog.
    click(&mut app, "tk-detail-v1", t0 + Duration::from_secs(1));
    assert_eq!(app.ui.detail.focus, 0);
    click(&mut app, "tk-detail-v1", t0 + Duration::from_millis(1100));
    let d = app.ui.dialog.clone().expect("the package dialog");
    assert_eq!(d.title, "Client package");
    // Its option `Mark sent by hand` checks the package through gig-core
    // and asks for the channel, as `m` does in the list.
    assert_eq!(
        click_and_run(
            &mut app,
            "2. Mark sent by hand",
            t0 + Duration::from_secs(3)
        ),
        None
    );
    let d = app.ui.dialog.clone().expect("the channel dialog");
    assert_eq!(d.title, "Mark a package sent");
    click(&mut app, "1. Phone", t0 + Duration::from_secs(5));
    let out = app
        .ui
        .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    match app.settle(out) {
        Some(Outcome::Act(gig_tui::actions::Effect::Call(action))) => {
            gig_tui::actions::perform(&app.ctx, &mut app.ui, &action);
            app.refresh();
        }
        other => panic!("the sent call, got {other:?}"),
    }
    let r = app.ui.result.clone().expect("a result line");
    assert!(
        r.text
            .starts_with("recorded tk-detail-v1 as sent via phone"),
        "{}",
        r.text
    );
    // Still in Detail, which shows the package sent.
    assert!(app.ui.detail_open);
    let screen = draw(&app);
    let (_, y) = find(&screen, "tk-detail-v1");
    assert!(
        screen[usize::from(y)].contains("sent \u{b7} phone"),
        "{}",
        screen[usize::from(y)]
    );
    // The `n note` hint on the Next line is a button.
    click(&mut app, "n note", t0 + Duration::from_secs(9));
    assert_eq!(
        app.ui.form.as_ref().map(|f| f.title.as_str()),
        Some("Add a note \u{b7} tk-detail")
    );
}

// Detail's keys are order keys; left in the filter box they would be typed
// into the hidden filter and move Detail to another order.
#[test]
fn a_double_click_while_filtering_opens_detail_with_its_keys() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    register(&mut app, "tk-alpha", "First");
    let beta = register(&mut app, "tk-beta", "Second");
    press(&mut app, KeyCode::Char('f'), KeyModifiers::NONE);
    for c in "tk".chars() {
        press(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    assert_eq!(app.ui.focus, Focus::Input(InputMode::Filter));
    let t0 = Instant::now();
    click(&mut app, "tk-beta", t0);
    click(&mut app, "tk-beta", t0 + Duration::from_millis(100));
    assert!(app.ui.detail_open);
    assert_eq!(app.ui.focus, Focus::List);
    assert_eq!(app.ui.filter(), "tk", "the filter stays, as Enter keeps it");
    assert_eq!(app.ui.subject().order().map(|r| r.order.id), Some(beta));
    press(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
    assert_eq!(
        app.ui.form.as_ref().map(|f| f.title.as_str()),
        Some("Add a note \u{b7} tk-beta")
    );
}

#[test]
fn money_bars_pick_a_month_rows_select_and_history_rows_open_detail() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    let id = register(&mut app, "tk-paid-out", "Paid out");
    let today = gig_core::clock::today();
    for (col, v) in [
        ("started_at", "2026-01-02T00:00:00Z"),
        ("delivered_at", "2026-01-03T00:00:00Z"),
    ] {
        gig_core::repo::orders::set_text(&app.ctx.conn, id, col, Some(v)).unwrap();
    }
    gig_core::repo::orders::set_status(&app.ctx.conn, id, gig_core::models::OrderStatus::Delivered)
        .unwrap();
    gig_core::services::orders::paid(
        &app.ctx,
        Some("tk-paid-out"),
        Some(&today),
        None,
        None,
        None,
    )
    .unwrap();
    gig_core::repo::orders::set_text(&app.ctx.conn, id, "received_at", Some(&today)).unwrap();
    let owed = register(&mut app, "tk-owed", "Still owed");
    gig_core::repo::orders::set_text(&app.ctx.conn, owed, "delivered_at", Some(&today)).unwrap();
    gig_core::repo::orders::set_status(
        &app.ctx.conn,
        owed,
        gig_core::models::OrderStatus::Delivered,
    )
    .unwrap();
    app.refresh();
    let t0 = Instant::now();
    click(&mut app, "tab to switch", t0);
    assert_eq!(app.ui.view, View::Money);
    // The current month's bar: its month name, bold, last on the row.
    let month = &app.ui.data.money.by_month.last().unwrap().label.clone();
    let screen = draw(&app);
    // The heading names two months; the month row names all twelve.
    let (_, months_y) = find(&screen, "Feb");
    let x = screen[usize::from(months_y)].trim_end().len() as u16 - 2;
    let ev = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: months_y,
        modifiers: KeyModifiers::NONE,
    };
    let out = app.ui.handle_mouse(ev, t0 + Duration::from_secs(1));
    app.settle(out);
    assert_eq!(app.ui.money_month.as_ref(), Some(month));
    // Its row and the owed one: a click selects, Enter goes to the order.
    click(&mut app, "tk-owed", t0 + Duration::from_secs(2));
    assert_eq!(app.ui.selected_money(), Some(owed));
    click(&mut app, "tk-paid-out", t0 + Duration::from_secs(3));
    assert_eq!(app.ui.selected_money(), Some(id));
    press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!((app.ui.view, app.ui.selected), (View::Orders, Some(id)));
    // History: a double-click opens Detail, Esc comes back to History.
    click(&mut app, "tab to switch", t0 + Duration::from_secs(4));
    click(&mut app, "tab to switch", t0 + Duration::from_secs(5));
    assert_eq!(app.ui.view, View::History);
    click(&mut app, "tk-owed", t0 + Duration::from_secs(6));
    click(&mut app, "tk-owed", t0 + Duration::from_millis(6100));
    assert!(app.ui.detail_open);
    assert_eq!(app.ui.subject().order().map(|r| r.order.id), Some(owed));
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!((app.ui.view, app.ui.detail_open), (View::History, false));
}

#[test]
fn the_docked_picker_previews_on_click_and_writes_the_slot_of_the_appearance() {
    let dir = TempDir::new().unwrap();
    let mut app = app_in(dir.path(), &Tui::default());
    assert_eq!(app.theme.name, "gig-dark");
    press(&mut app, KeyCode::Char('T'), KeyModifiers::SHIFT);
    assert_eq!(app.ui.picker.as_ref().unwrap().key, "tui.theme_dark");
    // Docked: the status line stays under it.
    let screen = draw(&app);
    assert!(screen[usize::from(H - 1)].contains("\u{25b8}\u{25b8} orders"));
    let t0 = Instant::now();
    click(&mut app, "nord", t0);
    assert_eq!(app.ui.picker.as_ref().unwrap().highlighted(), Some("nord"));
    click(&mut app, "nord", t0 + Duration::from_millis(100));
    assert!(app.ui.picker.is_none());
    assert_eq!(app.theme.name, "nord");
    let file = std::fs::read_to_string(&app.ctx.paths.config_file).unwrap();
    assert_eq!(file, "[tui]\ntheme_dark = \"nord\"\n");
    // A click above the dock closes it and restores the theme in use.
    press(&mut app, KeyCode::Char('T'), KeyModifiers::SHIFT);
    click(&mut app, "dracula", t0 + Duration::from_secs(2));
    let ev = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 3,
        modifiers: KeyModifiers::NONE,
    };
    let out = app.ui.handle_mouse(ev, t0 + Duration::from_secs(4));
    app.settle(out);
    assert!(app.ui.picker.is_none());
    assert_eq!(app.theme.name, "nord");
}
