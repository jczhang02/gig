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
    let config = Config::load(&paths.config_file).unwrap();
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
