//! User theme files and the catalogue of available themes
//! (docs/v2/TUI-DESIGN.md section 14.2; the format is the 2026-09-29
//! section 15 with the slot `active` added).
//!
//! A theme file is `<themes_dir>/<name>.toml` with exactly the 16 slot keys
//! of the built-ins, each `"#rrggbb"`. A user file shadows the built-in of
//! the same name. Broken files never block anything: they are reported and
//! skipped.

use crate::theme::{Theme, SLOTS};
use gig_core::config::THEME_AUTO;
use ratatui::style::Color;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// A theme file that could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    pub path: PathBuf,
    /// Theme name (file stem).
    pub name: String,
    /// What is wrong, naming the key when there is one.
    pub detail: String,
}

impl Broken {
    /// `theme <name>: <detail>`.
    pub fn reason(&self) -> String {
        format!("theme {}: {}", self.name, self.detail)
    }
}

/// Every available theme: the built-ins in their order (a user file of the
/// same name takes the built-in's place), then the other user themes
/// alphabetically.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub themes: Vec<Theme>,
    pub broken: Vec<Broken>,
    /// Names that come from a file (shadowing a built-in or not).
    pub user: std::collections::BTreeSet<String>,
}

impl Catalog {
    /// Built-ins plus the files in `dir`. A missing directory is not an error.
    pub fn load(dir: &Path) -> Self {
        let mut themes: Vec<Theme> = Theme::BUILTIN.to_vec();
        let mut broken = Vec::new();
        let mut user = Vec::new();
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                let mut files: Vec<(String, PathBuf)> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml"))
                    .map(|p| {
                        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned());
                        (stem.unwrap_or_default(), p)
                    })
                    .collect();
                files.sort();
                for (name, path) in files {
                    // A file whose name cannot be a theme name is reported,
                    // not skipped silently.
                    if theme_name(&path).is_none() {
                        let detail = "file name must be lowercase letters, digits and -".into();
                        broken.push(Broken { path, name, detail });
                        continue;
                    }
                    // `theme = "auto"` means the terminal's choice, so a
                    // file of that name could never be selected.
                    if name == THEME_AUTO {
                        let detail = "auto is reserved for following the terminal".into();
                        broken.push(Broken { path, name, detail });
                        continue;
                    }
                    match read_and_parse(&path, &name) {
                        Ok(t) => user.push(t),
                        Err(detail) => broken.push(Broken { path, name, detail }),
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => broken.push(Broken {
                path: dir.to_path_buf(),
                name: String::new(),
                detail: e.to_string(),
            }),
        }
        let user_names = user.iter().map(|t: &Theme| t.name.to_string()).collect();
        for t in user {
            match themes.iter_mut().find(|b| b.name == t.name) {
                Some(slot) => *slot = t,
                None => themes.push(t),
            }
        }
        Self {
            themes,
            broken,
            user: user_names,
        }
    }

    /// Names in listing and cycling order.
    pub fn names(&self) -> Vec<&str> {
        self.themes.iter().map(|t| t.name.as_ref()).collect()
    }

    pub fn get(&self, name: &str) -> Option<&Theme> {
        self.themes.iter().find(|t| t.name == name)
    }

    /// The theme called `name`, plus a warning for the message row. An
    /// unknown name or a broken file falls back to `gig-dark` with the
    /// reason; a theme below the contrast thresholds still loads, with its
    /// first failure as the warning.
    pub fn pick(&self, name: &str) -> (Theme, Option<String>) {
        let default = || {
            self.get(Theme::DEFAULT_NAME)
                .cloned()
                .unwrap_or(Theme::GIG_DARK)
        };
        if let Some(b) = self.broken.iter().find(|b| b.name == name) {
            let warning = format!("{}, using {}", b.reason(), Theme::DEFAULT_NAME);
            return (default(), Some(warning));
        }
        match self.get(name) {
            Some(t) => {
                let warning = t
                    .contrast_failure()
                    .map(|f| format!("theme {}: {f}", t.name));
                (t.clone(), warning)
            }
            None => (
                default(),
                Some(format!(
                    "unknown theme \"{name}\", using {}",
                    Theme::DEFAULT_NAME
                )),
            ),
        }
    }
}

/// `Some(stem)` for `<stem>.toml` with a stem of `[a-z0-9][a-z0-9-]*`.
fn theme_name(path: &Path) -> Option<String> {
    if path.extension()? != "toml" {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let mut chars = stem.chars();
    let first = chars.next()?;
    let ok = (first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    ok.then(|| stem.to_string())
}

/// Parse one theme file. The name is the file stem. Errors read
/// `theme <name>: <reason>` and name the offending key.
pub fn load_file(path: &Path) -> Result<Theme, String> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    read_and_parse(path, &name).map_err(|detail| format!("theme {name}: {detail}"))
}

fn read_and_parse(path: &Path, name: &str) -> Result<Theme, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse(name, &text)
}

/// Parse theme file content into a theme called `name`.
pub fn parse(name: &str, text: &str) -> Result<Theme, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| {
        let msg = e.message().trim_end().to_string();
        format!("not valid TOML: {msg}")
    })?;
    if let Some(key) = table.keys().find(|k| !SLOTS.contains(&k.as_str())) {
        return Err(format!("unknown key \"{key}\""));
    }
    if let Some(key) = SLOTS.iter().find(|k| !table.contains_key(**k)) {
        return Err(format!("missing key \"{key}\""));
    }
    let mut theme = Theme::GIG_DARK;
    theme.name = Cow::Owned(name.to_string());
    for key in SLOTS {
        let colour = table[key]
            .as_str()
            .and_then(parse_hex)
            .ok_or_else(|| format!("\"{key}\" is not #rrggbb"))?;
        *theme.slot_mut(key).expect("slot") = colour;
    }
    Ok(theme.with_chips())
}

/// A theme as a theme file (section 14.2): the 16 slot keys in file order,
/// aligned, each `"#rrggbb"`, after a comment naming where it came from.
pub fn to_toml(theme: &Theme, comment: &str) -> String {
    let mut out = String::new();
    for line in comment.lines() {
        out.push_str(&format!("# {line}\n"));
    }
    let w = SLOTS.iter().map(|k| k.len()).max().unwrap_or(0);
    for key in SLOTS {
        let hex = match theme.slot(key) {
            Some(Color::Rgb(r, g, b)) => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => "#000000".to_string(),
        };
        out.push_str(&format!("{key:<w$} = \"{hex}\"\n"));
    }
    out
}

/// Where `c` in the theme picker copies built-in `name`.
pub fn copy_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}-copy.toml"))
}

/// `c` in the theme picker: write built-in `name` to
/// `<dir>/<name>-copy.toml`, creating the directory. An existing copy is
/// never overwritten (it holds the user's edits); the flag says whether the
/// file was written now.
pub fn copy_builtin(dir: &Path, name: &str) -> std::io::Result<(PathBuf, bool)> {
    let theme = Theme::builtin(name).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{name} is not a built-in theme"),
        )
    })?;
    let path = copy_path(dir, name);
    if path.exists() {
        return Ok((path, false));
    }
    std::fs::create_dir_all(dir)?;
    let comment = format!(
        "gig theme, copied from the built-in {name}.\n\
         The file name is the theme name; every key is a colour \"#rrggbb\".\n\
         Slots and rules: docs/v2/TUI-DESIGN.md sections 2 and 14."
    );
    std::fs::write(&path, to_toml(&theme, &comment))?;
    Ok((path, true))
}

/// Modification times of the `.toml` files in the themes directory, for hot
/// reload on the refresh tick (TUI-SPEC section 7). Equal stamps mean
/// nothing was added, removed or rewritten.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stamps(Vec<(PathBuf, Option<std::time::SystemTime>)>);

impl Stamps {
    pub fn scan(dir: &Path) -> Self {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Self::default();
        };
        let mut v: Vec<_> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .map(|p| {
                let m = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                (p, m)
            })
            .collect();
        v.sort();
        Self(v)
    }
}

/// `#rrggbb`, hex digits in either case.
fn parse_hex(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The complete example of the 2026-09-29 TUI-DESIGN.md section 15,
    /// with `active` added.
    const MOCHA_SOFT: &str = r##"
bg       = "#1e1e2e"
surface  = "#181825"
sel      = "#313244"
border   = "#45475a"
text     = "#cdd6f4"
muted    = "#a6adc8"
dim      = "#7f849c"
accent   = "#b4befe"
key      = "#cdd6f4"
unpaid   = "#f38ba8"
warranty = "#fab387"
active   = "#a6e3a1"
queued   = "#89b4fa"
archived = "#969cb4"
bar      = "#6c7086"
bar_now  = "#B4BEFE"
"##;

    fn write(dir: &Path, file: &str, text: &str) -> PathBuf {
        let path = dir.join(file);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_custom_theme_file_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "mocha-soft.toml", MOCHA_SOFT);
        let t = load_file(&path).unwrap();
        assert_eq!(t.name, "mocha-soft");
        assert_eq!(t.accent, Color::Rgb(0xb4, 0xbe, 0xfe));
        assert_eq!(t.bar_now, t.accent, "upper-case hex digits parse");
        assert_eq!(t.bg, Theme::CATPPUCCIN_MOCHA.bg);
        assert!(t.contrast_failure().is_none());

        let cat = Catalog::load(dir.path());
        assert!(cat.broken.is_empty());
        assert_eq!(cat.names().len(), 9);
        assert_eq!(cat.names()[8], "mocha-soft");
        let (picked, warning) = cat.pick("mocha-soft");
        assert_eq!(picked, t);
        assert_eq!(warning, None);
    }

    #[test]
    fn a_file_without_active_is_invalid() {
        let old = MOCHA_SOFT.replace("active   = \"#a6e3a1\"\n", "");
        assert_eq!(
            parse("mocha-soft", &old).unwrap_err(),
            "missing key \"active\""
        );
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "mocha-soft.toml", &old);
        assert_eq!(
            load_file(&path).unwrap_err(),
            "theme mocha-soft: missing key \"active\""
        );
        let (t, w) = Catalog::load(dir.path()).pick("mocha-soft");
        assert_eq!(t, Theme::GIG_DARK);
        assert_eq!(
            w.unwrap(),
            "theme mocha-soft: missing key \"active\", using gig-dark"
        );
    }

    #[test]
    fn a_loaded_file_has_its_own_chips() {
        let t = parse("mocha-soft", MOCHA_SOFT).unwrap();
        assert_eq!(
            t.chip(gig_core::models::OrderStatus::InProgress),
            Theme::CATPPUCCIN_MOCHA.chip(gig_core::models::OrderStatus::InProgress)
        );
        let red = parse("x", &MOCHA_SOFT.replace("\"#a6e3a1\"", "\"#ff0000\"")).unwrap();
        let (_, fill) = red.chip(gig_core::models::OrderStatus::InProgress);
        assert_eq!(fill, Color::Rgb(0x4b, 0x18, 0x25), "mix(#ff0000, bg, 0.20)");
    }

    #[test]
    fn a_file_named_auto_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "auto.toml", MOCHA_SOFT);
        let cat = Catalog::load(dir.path());
        assert_eq!(cat.names().len(), 8);
        assert_eq!(
            cat.broken[0].reason(),
            "theme auto: auto is reserved for following the terminal"
        );
    }

    #[test]
    fn bad_files_name_the_key() {
        let missing = MOCHA_SOFT.replace("bar      = \"#6c7086\"\n", "");
        assert_eq!(
            parse("mocha-soft", &missing).unwrap_err(),
            "missing key \"bar\""
        );
        let unknown = format!("{MOCHA_SOFT}error = \"#ff0000\"\n");
        assert_eq!(parse("x", &unknown).unwrap_err(), "unknown key \"error\"");
        for bad in ["\"#a6adc\"", "\"a6adc8\"", "\"#a6adcg\"", "12"] {
            let text = MOCHA_SOFT.replace("\"#a6adc8\"", bad);
            assert_eq!(
                parse("x", &text).unwrap_err(),
                "\"muted\" is not #rrggbb",
                "{bad}"
            );
        }
        assert!(parse("x", "bg = ")
            .unwrap_err()
            .starts_with("not valid TOML"));

        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "mocha-soft.toml", &missing);
        assert_eq!(
            load_file(&path).unwrap_err(),
            "theme mocha-soft: missing key \"bar\""
        );
    }

    #[test]
    fn user_files_shadow_builtins_and_bad_ones_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "nord.toml", MOCHA_SOFT);
        write(dir.path(), "zz-broken.toml", "bg = \"#000000\"\n");
        write(dir.path(), "aa-extra.toml", MOCHA_SOFT);
        write(dir.path(), "Upper.toml", MOCHA_SOFT);
        write(dir.path(), "notes.txt", "ignored");
        let cat = Catalog::load(dir.path());
        assert_eq!(
            cat.names(),
            [
                "gig-dark",
                "gig-light",
                "catppuccin-mocha",
                "catppuccin-latte",
                "tokyonight",
                "gruvbox-dark",
                "nord",
                "dracula",
                "aa-extra"
            ]
        );
        assert_eq!(
            cat.get("nord").unwrap().accent,
            Color::Rgb(0xb4, 0xbe, 0xfe)
        );
        let broken: Vec<&str> = cat.broken.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(broken, ["Upper", "zz-broken"]);
        let (_, w) = cat.pick("Upper");
        assert_eq!(
            w.unwrap(),
            "theme Upper: file name must be lowercase letters, digits and -, using gig-dark"
        );

        let (t, w) = cat.pick("zz-broken");
        assert_eq!(t, Theme::GIG_DARK);
        assert_eq!(
            w.unwrap(),
            "theme zz-broken: missing key \"surface\", using gig-dark"
        );
        let (t, w) = cat.pick("nrod");
        assert_eq!(t, Theme::GIG_DARK);
        assert_eq!(w.unwrap(), "unknown theme \"nrod\", using gig-dark");
        assert_eq!(cat.pick("gig-dark"), (Theme::GIG_DARK, None));
    }

    #[test]
    fn a_low_contrast_file_loads_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "murky.toml",
            &MOCHA_SOFT.replace("\"#a6adc8\"", "\"#45475a\""),
        );
        let (t, w) = Catalog::load(dir.path()).pick("murky");
        assert_eq!(t.name, "murky");
        assert!(w.unwrap().starts_with("theme murky: muted "), "warning");
    }

    #[test]
    fn missing_directory_gives_the_builtins() {
        let cat = Catalog::load(Path::new("/nonexistent/gig/themes"));
        assert_eq!(cat.names().len(), 8);
        assert!(cat.broken.is_empty());
    }

    #[test]
    fn builtins_round_trip_through_the_file_format() {
        for t in Theme::BUILTIN {
            let text = to_toml(&t, "a comment\nover two lines");
            assert!(text.starts_with("# a comment\n# over two lines\nbg       = \"#"));
            assert_eq!(parse(&t.name, &text).unwrap(), t);
        }
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("themes");
        let (path, fresh) = copy_builtin(&sub, "dracula").unwrap();
        assert!(fresh && path.ends_with("themes/dracula-copy.toml"));
        let (_, again) = copy_builtin(&sub, "dracula").unwrap();
        assert!(!again, "an existing copy is kept");
        assert!(copy_builtin(&sub, "nope").is_err());
        let cat = Catalog::load(&sub);
        assert!(cat.user.contains("dracula-copy"));
        assert_eq!(cat.names().last(), Some(&"dracula-copy"));
    }

    #[test]
    fn stamps_change_with_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = Stamps::scan(dir.path());
        assert_eq!(a, Stamps::scan(dir.path()));
        write(dir.path(), "notes.txt", "ignored");
        assert_eq!(a, Stamps::scan(dir.path()));
        write(dir.path(), "x.toml", MOCHA_SOFT);
        let b = Stamps::scan(dir.path());
        assert_ne!(a, b);
        let f = std::fs::File::options()
            .write(true)
            .open(dir.path().join("x.toml"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(9))
            .unwrap();
        assert_ne!(b, Stamps::scan(dir.path()));
        assert_eq!(Stamps::scan(Path::new("/nonexistent")), Stamps::default());
    }
}
