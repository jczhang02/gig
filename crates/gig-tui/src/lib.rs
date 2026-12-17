//! gig-tui: the terminal dashboard behind `gig tui`. See docs/v2/TUI-SPEC.md.
//!
//! Reads and writes go through gig-core, the same service functions the CLI
//! calls. This crate owns the terminal, the event loop, and the drawing.

pub mod actions;
pub mod app;
pub mod clipboard;
pub mod commands;
pub mod data;
pub mod dialog;
pub mod dock;
pub mod editor;
pub mod form;
pub mod fuzzy;
pub mod help;
pub mod icons;
pub mod mouse;
pub mod picker;
pub mod settings;
pub mod terminal;
pub mod text;
pub mod theme;
pub mod themes;
pub mod ui;
pub mod upload;
pub mod views;

use dock::ResultLine;
use gig_core::config::{Paths, Tui, THEME_AUTO};
use gig_core::services::Ctx;
use gig_core::Result;
use std::io::Write;
use theme::{Appearance, Theme};
use themes::Catalog;

/// Command-line flags of the dashboard (bare `gig` or `gig tui`). `None`
/// means "not given", so config and environment values survive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opts {
    /// `--theme <name|auto>`
    pub theme: Option<String>,
    /// `--no-icons` maps to `Some(false)`.
    pub icons: Option<bool>,
    /// `--refresh <seconds>`; 0 disables the timer.
    pub refresh_seconds: Option<u64>,
    /// `--mouse` / `--no-mouse`.
    pub mouse: Option<bool>,
}

/// Effective settings: config file, then flags, then `GIG_TUI_*` (TUI-SPEC
/// section 8).
pub fn resolve_settings(config: &Tui, opts: &Opts) -> Result<Tui> {
    resolve_with_env(config, opts, |k| {
        std::env::var(k).ok().filter(|v| !v.is_empty())
    })
}

fn resolve_with_env(
    config: &Tui,
    opts: &Opts,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Tui> {
    let mut tui = apply_flags(config, opts);
    tui.apply_overrides(env)?;
    Ok(tui)
}

fn apply_flags(config: &Tui, opts: &Opts) -> Tui {
    let mut tui = config.clone();
    if let Some(v) = &opts.theme {
        tui.theme = v.clone();
    }
    if let Some(v) = opts.icons {
        tui.icons = v;
    }
    if let Some(v) = opts.refresh_seconds {
        tui.refresh_seconds = v;
    }
    if let Some(v) = opts.mouse {
        tui.mouse = v;
    }
    tui
}

pub fn theme_name(settings: &Tui, appearance: Appearance) -> &str {
    if settings.theme != THEME_AUTO {
        return &settings.theme;
    }
    match appearance {
        Appearance::Dark => &settings.theme_dark,
        Appearance::Light => &settings.theme_light,
    }
}

pub fn theme_key(settings: &Tui, appearance: Appearance) -> &'static str {
    if settings.theme != THEME_AUTO {
        return "tui.theme";
    }
    match appearance {
        Appearance::Dark => "tui.theme_dark",
        Appearance::Light => "tui.theme_light",
    }
}

/// Theme and icons for gig's printed output on a terminal: the dashboard's
/// theme choice (config, then `opts`, then `GIG_TUI_*`) and colour mode,
/// with no database and no terminal takeover. A config that does not load
/// gives the defaults; printing never fails over its looks. `auto` takes the
/// dark slot, as when the terminal does not answer: asking it would need raw
/// mode around every command.
pub fn print_look(opts: &Opts) -> (Theme, icons::Icons) {
    let config = Paths::from_env().ok().and_then(|p| {
        gig_core::config::Config::load(&p.config_file)
            .ok()
            .map(|c| (p, c))
    });
    let (themes_dir, tui) = match config {
        Some((paths, config)) => (Some(paths.themes_dir()), config.tui),
        None => (None, Tui::default()),
    };
    // A bad `GIG_TUI_*` value drops the environment's overrides, not the flags.
    let settings = resolve_settings(&tui, opts).unwrap_or_else(|_| apply_flags(&tui, opts));
    let theme = match themes_dir {
        Some(dir) => {
            let name = theme_name(&settings, Appearance::Dark);
            Catalog::load(&dir).pick(name).0
        }
        None => Theme::DARK,
    };
    let mode = theme::ColorMode::detect(|k| std::env::var(k).ok());
    (theme.for_mode(mode), icons::Icons::new(settings.icons))
}

// One amber line for everything the start has to say: the activity line
// holds one result, and the second would replace the first unread.
pub fn start_result(settings: &Tui, theme_warning: Option<String>) -> Option<ResultLine> {
    let light = settings.light.map(|_| {
        "[tui] light is ignored: theme = \"auto\" follows the terminal, theme_light names its light theme"
            .to_string()
    });
    let parts: Vec<String> = theme_warning.into_iter().chain(light).collect();
    if parts.is_empty() {
        return None;
    }
    Some(ResultLine::warning(parts.join(" \u{b7} ")))
}

/// `--list-themes`: every available name on `out`, one per line; broken
/// theme files on `err` as `gig: theme <file>: <reason>`. Needs no database
/// and no terminal.
pub fn list_themes(out: &mut impl Write, err: &mut impl Write) -> Result<()> {
    let catalog = Catalog::load(&Paths::from_env()?.themes_dir());
    for name in catalog.names() {
        writeln!(out, "{name}")?;
    }
    for b in &catalog.broken {
        writeln!(err, "gig: theme {}: {}", b.path.display(), b.detail)?;
    }
    Ok(())
}

/// Entry point of the dashboard: open the database once, take over the
/// terminal, run the event loop, and restore the terminal on every exit path.
pub fn run(opts: Opts) -> Result<()> {
    let ctx = Ctx::open()?;
    let settings = resolve_settings(&ctx.config.tui, &opts)?;
    let catalog = Catalog::load(&ctx.paths.themes_dir());
    let here = std::env::current_dir()
        .ok()
        .and_then(|d| gig_core::context::canonical(d).ok())
        .and_then(|d| gig_core::context::resolve_for(&ctx.conn, &d).ok().flatten());
    let mut term = terminal::enter()?;
    let _guard = terminal::Guard;
    // Asked in raw mode, before crossterm reads input. A pinned theme is
    // asked too: choosing auto in the session then takes the slot of the
    // real background. No answer means dark (TUI-SPEC section 7).
    let appearance = terminal::background().unwrap_or(Appearance::Dark);
    let (theme, warning) = catalog.pick(theme_name(&settings, appearance));
    let mode = theme::ColorMode::detect(|k| std::env::var(k).ok());
    let theme = theme.for_mode(mode);
    let mut app = app::App::new(
        ctx,
        &settings,
        theme,
        catalog,
        mode,
        appearance,
        data::Calendar::Local,
    );
    app.refresh();
    if let Some(order) = here {
        app.ui.preselect(order.id);
    }
    app.ui.result = start_result(&settings, warning);
    // TUI-SPEC 8.2: capture the mouse when `tui.mouse` says so.
    let _ = app.set_mouse(settings.mouse);
    app.run_loop(&mut term)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn resolve(config: &Tui, opts: &Opts, env: &[(&str, &str)]) -> Tui {
        let env: BTreeMap<&str, &str> = env.iter().copied().collect();
        resolve_with_env(config, opts, |k| env.get(k).map(|v| v.to_string())).unwrap()
    }

    fn with_theme(theme: &str) -> Tui {
        Tui {
            theme: theme.into(),
            ..Tui::default()
        }
    }

    fn flag(theme: &str) -> Opts {
        Opts {
            theme: Some(theme.into()),
            ..Opts::default()
        }
    }

    #[test]
    fn flags_override_config_only_when_given() {
        let cfg = Tui {
            refresh_seconds: 5,
            ..Tui::default()
        };
        assert_eq!(resolve(&cfg, &Opts::default(), &[]), cfg);
        let got = resolve(
            &cfg,
            &Opts {
                theme: Some("auto".into()),
                icons: Some(false),
                refresh_seconds: Some(0),
                mouse: Some(false),
            },
            &[],
        );
        assert_eq!(
            got,
            Tui {
                icons: false,
                refresh_seconds: 0,
                mouse: false,
                ..Tui::default()
            }
        );
    }

    #[test]
    fn theme_precedence_config_flag_env() {
        let none = Opts::default();
        assert_eq!(resolve(&Tui::default(), &none, &[]).theme, "auto");
        assert_eq!(resolve(&with_theme("nord"), &none, &[]).theme, "nord");
        assert_eq!(
            resolve(&with_theme("nord"), &flag("dracula"), &[]).theme,
            "dracula"
        );
        assert_eq!(
            resolve(&with_theme("nord"), &flag("auto"), &[]).theme,
            "auto"
        );
        let env = [
            ("GIG_TUI_THEME", "tokyonight"),
            ("GIG_TUI_THEME_DARK", "dracula"),
            ("GIG_TUI_THEME_LIGHT", "catppuccin-latte"),
        ];
        let got = resolve(&with_theme("nord"), &flag("auto"), &env);
        assert_eq!(
            (
                got.theme.as_str(),
                got.theme_dark.as_str(),
                got.theme_light.as_str()
            ),
            ("tokyonight", "dracula", "catppuccin-latte")
        );
    }

    #[test]
    fn the_start_names_an_old_light_key_in_one_amber_line() {
        assert_eq!(start_result(&Tui::default(), None), None);
        let old = Tui {
            light: Some(true),
            ..Tui::default()
        };
        let r = start_result(&old, None).unwrap();
        assert_eq!(r.kind, dock::ResultKind::Warning);
        assert!(r.text.starts_with("[tui] light is ignored"), "{}", r.text);
        // `light = false` is just as dead.
        let off = Tui {
            light: Some(false),
            ..Tui::default()
        };
        assert!(start_result(&off, None).is_some());
        let both =
            start_result(&old, Some("unknown theme \"nrod\", using gig-dark".into())).unwrap();
        assert!(
            both.text
                .starts_with("unknown theme \"nrod\", using gig-dark \u{b7} [tui] light"),
            "{}",
            both.text
        );
        let theme_only = start_result(&Tui::default(), Some("x".into())).unwrap();
        assert_eq!(theme_only.text, "x");
    }

    #[test]
    fn auto_follows_the_appearance_and_a_name_pins() {
        let auto = Tui {
            theme_dark: "nord".into(),
            theme_light: "catppuccin-latte".into(),
            ..Tui::default()
        };
        assert_eq!(theme_name(&auto, Appearance::Dark), "nord");
        assert_eq!(theme_name(&auto, Appearance::Light), "catppuccin-latte");
        assert_eq!(theme_key(&auto, Appearance::Dark), "tui.theme_dark");
        assert_eq!(theme_key(&auto, Appearance::Light), "tui.theme_light");
        let pinned = Tui {
            theme: "dracula".into(),
            ..auto
        };
        for a in [Appearance::Dark, Appearance::Light] {
            assert_eq!(theme_name(&pinned, a), "dracula");
            assert_eq!(theme_key(&pinned, a), "tui.theme");
        }
        // The defaults name built-ins of the matching appearance.
        let d = Tui::default();
        let dark = Theme::builtin(theme_name(&d, Appearance::Dark)).unwrap();
        let light = Theme::builtin(theme_name(&d, Appearance::Light)).unwrap();
        assert_eq!(Appearance::of(dark.bg), Appearance::Dark);
        assert_eq!(Appearance::of(light.bg), Appearance::Light);
    }
}
