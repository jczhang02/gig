//! Paths and config.toml. This module is the only one that reads `$XDG_*`, `$HOME`
//! and `$GIG_*` environment variables. It never sees a secret: a config file that
//! contains one is refused (see `secrets.rs` for where secrets live).

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) mod edit;
pub mod schema;

pub const DB_FILE_NAME: &str = "gig-v2.db";
pub const LEGACY_DB_FILE_NAME: &str = "gig.db";

/// Resolved filesystem locations. Always absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub db_file: PathBuf,
    pub legacy_db_file: PathBuf,
    pub config_file: PathBuf,
    pub secrets_file: PathBuf,
    pub backups_dir: PathBuf,
}

impl Paths {
    // GIG_HOME puts everything under one directory (tests, portable
    // setups), and General::default moves the project roots with it, so a
    // sandbox never writes under $HOME.
    pub fn from_env() -> Result<Self> {
        if let Some(root) = std::env::var_os("GIG_HOME").filter(|v| !v.is_empty()) {
            let root = PathBuf::from(root);
            if !root.is_absolute() {
                return Err(Error::Config("GIG_HOME must be an absolute path".into()));
            }
            return Ok(Self::under_root(&root));
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| Error::Config("HOME is not set to an absolute path".into()))?;
        let data_dir = xdg_dir("XDG_DATA_HOME", &home, ".local/share").join("gig");
        let config_dir = xdg_dir("XDG_CONFIG_HOME", &home, ".config").join("gig");
        let state_dir = xdg_dir("XDG_STATE_HOME", &home, ".local/state").join("gig");
        Ok(Self::build(data_dir, config_dir, state_dir))
    }

    pub fn under_root(root: &Path) -> Self {
        Self::build(root.join("data"), root.join("config"), root.join("state"))
    }

    fn build(data_dir: PathBuf, config_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            db_file: data_dir.join(DB_FILE_NAME),
            legacy_db_file: data_dir.join(LEGACY_DB_FILE_NAME),
            config_file: config_dir.join("config.toml"),
            secrets_file: config_dir.join("secrets.toml"),
            backups_dir: state_dir.join("backups"),
            data_dir,
            config_dir,
            state_dir,
        }
    }

    /// User theme files for the dashboard, `<config_dir>/themes/<name>.toml`.
    /// Optional; gig never creates it.
    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.data_dir,
            &self.config_dir,
            &self.state_dir,
            &self.backups_dir,
        ] {
            std::fs::create_dir_all(dir).map_err(|e| Error::PathUnavailable(dir.clone(), e))?;
            secure_dir(dir)?;
        }
        Ok(())
    }
}

fn xdg_dir(var: &str, home: &Path, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => {
            let p = PathBuf::from(v);
            if p.is_absolute() {
                return p;
            }
            home.join(fallback)
        }
        _ => home.join(fallback),
    }
}

#[cfg(unix)]
pub(crate) fn secure_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| Error::PathUnavailable(path.to_path_buf(), e))
}

#[cfg(not(unix))]
pub(crate) fn secure_dir(_path: &Path) -> Result<()> {
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub delivery: Delivery,
    pub tui: Tui,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub dev_root: PathBuf,
    pub archive_root: PathBuf,
    /// Empty means `<dev_root>/.drafts`.
    pub drafts_dir: PathBuf,
    pub templates_dir: PathBuf,
    pub default_cut_ratio: f64,
    pub default_currency: String,
    pub warranty_days: i64,
}

impl Default for General {
    fn default() -> Self {
        // GIG_HOME is a sandbox (tests, a portable setup): the project roots
        // move with it, so a sandboxed `gig new` never writes under $HOME.
        let sandbox = std::env::var_os("GIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let (dev_root, archive_root, templates_dir) = match sandbox {
            Some(root) => (
                root.join("dev"),
                root.join("archive"),
                root.join("templates"),
            ),
            None => {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("/"));
                (
                    home.join("dev/partjobs"),
                    home.join("Documents/archive/work"),
                    home.join(".agents/skills/partjob/templates"),
                )
            }
        };
        Self {
            dev_root,
            archive_root,
            drafts_dir: PathBuf::new(),
            templates_dir,
            default_cut_ratio: 0.6,
            default_currency: "CNY".into(),
            warranty_days: 15,
        }
    }
}

impl General {
    pub fn drafts_dir(&self) -> PathBuf {
        if self.drafts_dir.as_os_str().is_empty() {
            self.dev_root.join(".drafts")
        } else {
            self.drafts_dir.clone()
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Delivery {
    /// "s3:<name>", "folder:<name>", "baidupcs", or "" for no uploader.
    pub uploader: String,
    pub link_ttl_seconds: u32,
    pub short_link: ShortLink,
    pub baidupcs: Baidupcs,
    pub s3: BTreeMap<String, S3>,
    pub folder: BTreeMap<String, Folder>,
}

impl Default for Delivery {
    fn default() -> Self {
        Self {
            uploader: String::new(),
            link_ttl_seconds: 604_800,
            short_link: ShortLink::default(),
            baidupcs: Baidupcs::default(),
            s3: BTreeMap::new(),
            folder: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ShortLink {
    pub enabled: bool,
    pub endpoint: String,
}

/// `[delivery.baidupcs]`: the baidupcs-go CLI. baidupcs-go owns its own
/// login (BDUSS + STOKEN); gig never reads or stores Baidu credentials.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Baidupcs {
    /// The `baidupcs-go` executable, resolved on PATH when not a path.
    pub bin: String,
    /// Absolute netdisk folder that uploads go under.
    pub remote_root: String,
}

impl Default for Baidupcs {
    fn default() -> Self {
        Self {
            bin: "baidupcs-go".into(),
            remote_root: "/gig".into(),
        }
    }
}

/// `[delivery.folder.<name>]`: a directory the Folder Copy uploader copies
/// into, typically a VM shared folder.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Folder {
    /// The shared folder; it must exist (be mounted) when an upload runs.
    pub path: PathBuf,
}

/// One S3-compatible target. Credentials are not here; see `secrets::resolve_s3`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct S3 {
    pub bucket: String,
    pub region: String,
    pub endpoint: String,
    pub download_endpoint: Option<String>,
    pub path_style: bool,
    pub allow_insecure_http: bool,
}

/// `[tui]`: settings for `gig tui`. Flags override these; `GIG_TUI_*` overrides both.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Tui {
    /// `auto` follows the terminal's background: `theme_dark` on a dark one,
    /// `theme_light` on a light one. Any other value pins one theme, a
    /// built-in or a file in `Paths::themes_dir()`.
    pub theme: String,
    pub theme_dark: String,
    pub theme_light: String,
    /// Removed in favour of `theme = "auto"`. Still accepted, because the
    /// table refuses unknown keys and an old config.toml must keep loading;
    /// nothing reads its value, the dashboard only names it in a warning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light: Option<bool>,
    /// Nerd Font glyphs next to the text labels.
    pub icons: bool,
    /// Auto-refresh period; 0 disables the timer.
    pub refresh_seconds: u64,
    /// Mouse capture: clicks and the wheel. `M` toggles it at runtime.
    pub mouse: bool,
}

pub const THEME_AUTO: &str = "auto";

impl Default for Tui {
    fn default() -> Self {
        Self {
            theme: THEME_AUTO.into(),
            theme_dark: "gig-dark".into(),
            theme_light: "gig-light".into(),
            light: None,
            icons: true,
            refresh_seconds: 2,
            mouse: true,
        }
    }
}

impl Tui {
    /// Apply `GIG_TUI_THEME`, `GIG_TUI_THEME_DARK`, `GIG_TUI_THEME_LIGHT`,
    /// `GIG_TUI_ICONS`, `GIG_TUI_REFRESH_SECONDS` and `GIG_TUI_MOUSE`.
    /// Called by `gig tui` only, after its flags, for the env > flags > file
    /// precedence; `Config::load` leaves these variables alone.
    pub fn apply_env_overrides(&mut self) -> Result<()> {
        self.apply_overrides(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    pub fn apply_overrides(&mut self, env: impl Fn(&str) -> Option<String>) -> Result<()> {
        if let Some(v) = env("GIG_TUI_THEME") {
            self.theme = v;
        }
        if let Some(v) = env("GIG_TUI_THEME_DARK") {
            self.theme_dark = v;
        }
        if let Some(v) = env("GIG_TUI_THEME_LIGHT") {
            self.theme_light = v;
        }
        if let Some(v) = env("GIG_TUI_ICONS") {
            self.icons = parse_bool("GIG_TUI_ICONS", &v)?;
        }
        if let Some(v) = env("GIG_TUI_REFRESH_SECONDS") {
            self.refresh_seconds = v.parse().map_err(|_| {
                Error::Config("GIG_TUI_REFRESH_SECONDS must be a non-negative integer".into())
            })?;
        }
        if let Some(v) = env("GIG_TUI_MOUSE") {
            self.mouse = parse_bool("GIG_TUI_MOUSE", &v)?;
        }
        Ok(())
    }
}

fn parse_bool(var: &str, raw: &str) -> Result<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(Error::Config(format!(
            "{var} must be true or false (also 1/0, yes/no, on/off)"
        ))),
    }
}

const SECRET_KEYS: [&str; 3] = ["access_key", "secret_key", "token"];

impl Config {
    /// Load the file (defaults when absent), refuse secrets, apply `GIG_*` overrides.
    pub fn load(path: &Path) -> Result<Self> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(Error::PathUnavailable(path.to_path_buf(), e)),
        };
        cfg.apply_env_overrides()?;
        Ok(cfg)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let value: toml::Value = toml::from_str(text)?;
        if let Some(key) = find_secret_key(&value, "") {
            return Err(Error::Secrets(format!(
                "config.toml contains {key}; move it to secrets.toml or the environment (gig config split-secrets)"
            )));
        }
        Ok(value.try_into()?)
    }

    fn apply_env_overrides(&mut self) -> Result<()> {
        self.apply_overrides(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    /// The `GIG_*` overrides, read through `env` (tests pass a closure).
    fn apply_overrides(&mut self, env: impl Fn(&str) -> Option<String>) -> Result<()> {
        if let Some(v) = env("GIG_GENERAL_DEV_ROOT") {
            self.general.dev_root = PathBuf::from(v);
        }
        if let Some(v) = env("GIG_GENERAL_ARCHIVE_ROOT") {
            self.general.archive_root = PathBuf::from(v);
        }
        if let Some(v) = env("GIG_GENERAL_DRAFTS_DIR") {
            self.general.drafts_dir = PathBuf::from(v);
        }
        if let Some(v) = env("GIG_GENERAL_TEMPLATES_DIR") {
            self.general.templates_dir = PathBuf::from(v);
        }
        if let Some(v) = env("GIG_GENERAL_DEFAULT_CURRENCY") {
            self.general.default_currency = v;
        }
        if let Some(v) = env("GIG_GENERAL_DEFAULT_CUT_RATIO") {
            self.general.default_cut_ratio = v.parse().map_err(|_| {
                Error::Config("GIG_GENERAL_DEFAULT_CUT_RATIO must be a number".into())
            })?;
        }
        if let Some(v) = env("GIG_GENERAL_WARRANTY_DAYS") {
            self.general.warranty_days = v.parse().map_err(|_| {
                Error::Config("GIG_GENERAL_WARRANTY_DAYS must be an integer".into())
            })?;
        }
        if let Some(v) = env("GIG_DELIVERY_UPLOADER") {
            self.delivery.uploader = v;
        }
        if let Some(v) = env("GIG_DELIVERY_LINK_TTL_SECONDS") {
            self.delivery.link_ttl_seconds = v.parse().map_err(|_| {
                Error::Config("GIG_DELIVERY_LINK_TTL_SECONDS must be an integer".into())
            })?;
        }
        if let Some(v) = env("GIG_DELIVERY_BAIDUPCS_BIN") {
            self.delivery.baidupcs.bin = v;
        }
        if let Some(v) = env("GIG_DELIVERY_BAIDUPCS_REMOTE_ROOT") {
            self.delivery.baidupcs.remote_root = v;
        }
        // `GIG_TUI_*` is applied by `gig tui` only (gig_tui::resolve_settings),
        // so a malformed TUI variable cannot break the JSON commands.
        Ok(())
    }

    /// Write this config to `path`, editing the existing file in place: only
    /// keys whose value differs are touched, keys this config does not hold
    /// are removed, and comments, key order and formatting survive.
    pub fn save(&self, path: &Path) -> Result<()> {
        let want = toml::Table::try_from(self)?;
        let (_, mut doc) = edit::read_doc(path)?;
        edit::merge(doc.as_item_mut(), &want, "")?;
        edit::write_atomic(path, &doc.to_string())
    }

    /// `gig config set` and the dashboard's Settings view: validate `raw` for
    /// `key` (through `schema` when the key is listed there), set that one key
    /// in the file in place, and write it atomically. Returns the file's
    /// config after the write, without `GIG_*` overrides. Nothing is written
    /// when anything is refused.
    pub fn set_in_file(path: &Path, key: &str, raw: &str) -> Result<Self> {
        let (text, mut doc) = edit::read_doc(path)?;
        let current = Self::parse(&text)?;
        let value = current.value_for(key, raw)?;
        edit::set_key(&mut doc, key, &value)?;
        let new_text = doc.to_string();
        let cfg = Self::parse(&new_text).map_err(|e| match e {
            Error::TomlDe(e) => Error::InvalidInput(format!("invalid value for {key}: {e}")),
            other => other,
        })?;
        if new_text != text || !path.exists() {
            edit::write_atomic(path, &new_text)?;
        }
        Ok(cfg)
    }

    /// The typed value `raw` stands for at `key`: schema keys are validated,
    /// others are coerced to the type of the current value.
    fn value_for(&self, key: &str, raw: &str) -> Result<toml::Value> {
        if key.split('.').any(|p| SECRET_KEYS.contains(&p)) {
            return Err(Error::Secrets(format!(
                "{key} belongs in secrets.toml, not config"
            )));
        }
        if key == "tui.light" {
            return Err(Error::InvalidInput(
                "tui.light was removed; set tui.theme = auto, with tui.theme_light and tui.theme_dark"
                    .into(),
            ));
        }
        if schema::entry(key).is_some() {
            return schema::validate(key, raw);
        }
        let existing = self.get(key).ok();
        Ok(coerce(raw, existing.as_ref()))
    }

    /// Dot-notation read used by `gig config get`.
    pub fn get(&self, key: &str) -> Result<toml::Value> {
        let root = toml::Value::try_from(self)?;
        let mut cur = &root;
        for part in key.split('.') {
            cur = cur
                .get(part)
                .ok_or_else(|| Error::NotFound(format!("config key {key}")))?;
        }
        Ok(cur.clone())
    }

    /// Dot-notation write in memory, with the same checks as `set_in_file`.
    pub fn set(&mut self, key: &str, raw: &str) -> Result<()> {
        let value = self.value_for(key, raw)?;
        let mut root = toml::Value::try_from(&*self)?;
        let parts: Vec<&str> = key.split('.').collect();
        let (last, dirs) = parts
            .split_last()
            .ok_or_else(|| Error::InvalidInput("empty config key".into()))?;
        let mut cur = &mut root;
        for part in dirs {
            let table = cur
                .as_table_mut()
                .ok_or_else(|| Error::InvalidInput(format!("{key} is not a table path")))?;
            cur = table
                .entry((*part).to_string())
                .or_insert_with(|| toml::Value::Table(Default::default()));
        }
        let table = cur
            .as_table_mut()
            .ok_or_else(|| Error::InvalidInput(format!("{key} is not a table path")))?;
        table.insert((*last).to_string(), value);
        *self = root.try_into().map_err(|e: toml::de::Error| {
            Error::InvalidInput(format!("invalid value for {key}: {e}"))
        })?;
        Ok(())
    }

    /// The `[delivery.s3.<name>]` table; a missing one is a config error.
    pub fn s3_table(&self, name: &str) -> Result<&S3> {
        self.delivery
            .s3
            .get(name)
            .ok_or_else(|| Error::Config(format!("no [delivery.s3.{name}] section in config.toml")))
    }

    /// The `[delivery.folder.<name>]` table; a missing one is a config error.
    pub fn folder_table(&self, name: &str) -> Result<&Folder> {
        self.delivery.folder.get(name).ok_or_else(|| {
            Error::Config(format!(
                "no [delivery.folder.{name}] section in config.toml"
            ))
        })
    }

    /// The uploader name after "s3:", if any.
    pub fn s3_uploader_name(&self) -> Option<&str> {
        self.delivery
            .uploader
            .strip_prefix("s3:")
            .filter(|n| !n.is_empty())
    }
}

fn coerce(raw: &str, existing: Option<&toml::Value>) -> toml::Value {
    match existing {
        Some(toml::Value::String(_)) | None => {
            if let Ok(v) = raw.parse::<toml::Value>() {
                if !matches!(v, toml::Value::Table(_)) && existing.is_none() {
                    return v;
                }
            }
            toml::Value::String(raw.to_string())
        }
        Some(toml::Value::Integer(_)) => raw
            .parse::<i64>()
            .map(toml::Value::Integer)
            .unwrap_or_else(|_| toml::Value::String(raw.to_string())),
        Some(toml::Value::Float(_)) => raw
            .parse::<f64>()
            .map(toml::Value::Float)
            .unwrap_or_else(|_| toml::Value::String(raw.to_string())),
        Some(toml::Value::Boolean(_)) => match raw {
            "true" => toml::Value::Boolean(true),
            "false" => toml::Value::Boolean(false),
            _ => toml::Value::String(raw.to_string()),
        },
        Some(_) => raw
            .parse::<toml::Value>()
            .unwrap_or_else(|_| toml::Value::String(raw.to_string())),
    }
}

fn find_secret_key(value: &toml::Value, prefix: &str) -> Option<String> {
    let table = value.as_table()?;
    for (k, v) in table {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if SECRET_KEYS.contains(&k.as_str()) {
            return Some(path);
        }
        if let Some(found) = find_secret_key(v, &path) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_secrets_in_config() {
        let text = r#"
[delivery.s3.bj]
bucket = "b"
access_key = "AK"
"#;
        let err = Config::parse(text).unwrap_err();
        assert_eq!(err.code(), "secrets");
        assert!(err.to_string().contains("delivery.s3.bj.access_key"));

        let text = "[delivery.short_link]\ntoken = \"t\"\n";
        assert_eq!(Config::parse(text).unwrap_err().code(), "secrets");
    }

    #[test]
    fn parses_v2_layout() {
        let text = r#"
[general]
dev_root = "/tmp/p"
warranty_days = 10
[delivery]
uploader = "s3:bj"
[delivery.s3.bj]
bucket = "b"
region = "r"
endpoint = "https://x"
"#;
        let cfg = Config::parse(text).unwrap();
        assert_eq!(cfg.general.warranty_days, 10);
        assert_eq!(cfg.s3_uploader_name(), Some("bj"));
        assert_eq!(cfg.general.drafts_dir(), PathBuf::from("/tmp/p/.drafts"));
    }

    #[test]
    fn folder_tables_parse_and_refuse_unknown_fields() {
        let text = "[delivery]\nuploader = \"folder:vm\"\n[delivery.folder.vm]\npath = \"/mnt/virtiofs\"\n";
        let cfg = Config::parse(text).unwrap();
        assert_eq!(
            cfg.folder_table("vm").unwrap().path,
            PathBuf::from("/mnt/virtiofs")
        );
        assert_eq!(cfg.folder_table("x").unwrap_err().code(), "config");
        assert!(Config::parse("[delivery.folder.vm]\nhost = \"x\"\n").is_err());
    }

    #[test]
    fn baidupcs_section_defaults_parses_and_refuses_unknown_fields() {
        let cfg = Config::default();
        assert_eq!(cfg.delivery.baidupcs.bin, "baidupcs-go");
        assert_eq!(cfg.delivery.baidupcs.remote_root, "/gig");

        let text = "[delivery]\nuploader = \"baidupcs\"\n[delivery.baidupcs]\nbin = \"/opt/baidupcs-go\"\n";
        let cfg = Config::parse(text).unwrap();
        assert_eq!(cfg.delivery.uploader, "baidupcs");
        assert_eq!(cfg.delivery.baidupcs.bin, "/opt/baidupcs-go");
        assert_eq!(cfg.delivery.baidupcs.remote_root, "/gig");

        assert!(Config::parse("[delivery.baidupcs]\nbduss = \"x\"\n").is_err());
    }

    #[test]
    fn baidupcs_env_overrides() {
        let mut cfg = Config::default();
        cfg.apply_overrides(|k| match k {
            "GIG_DELIVERY_BAIDUPCS_BIN" => Some("/tmp/fake-baidupcs".into()),
            "GIG_DELIVERY_BAIDUPCS_REMOTE_ROOT" => Some("/deliveries".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(cfg.delivery.baidupcs.bin, "/tmp/fake-baidupcs");
        assert_eq!(cfg.delivery.baidupcs.remote_root, "/deliveries");
    }

    #[test]
    fn a_bad_tui_key_does_not_offer_the_removed_light() {
        let err = Config::parse("[tui]\nbogus = 1\n").unwrap_err().to_string();
        assert!(err.contains("unknown field `bogus`"), "{err}");
        assert!(err.contains("`theme_light`"), "{err}");
        assert!(!err.contains("`light`"), "{err}");
        assert!(Config::parse("[tui]\nlight = true\n").is_ok());
    }

    #[test]
    fn a_config_with_the_removed_bdpan_table_is_refused_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[delivery.bdpan]\nbin = \"bdpan\"\n").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert_eq!(err.code(), "config", "{err}");
        assert!(err.to_string().contains("unknown field `bdpan`"), "{err}");
    }

    #[test]
    fn unknown_fields_are_errors() {
        assert!(Config::parse("[general]\ndefault_uploader = \"x\"\n").is_err());
    }

    #[test]
    fn get_and_set_by_dots() {
        let mut cfg = Config::default();
        cfg.set("general.warranty_days", "20").unwrap();
        assert_eq!(cfg.general.warranty_days, 20);
        cfg.set("delivery.uploader", "s3:hk").unwrap();
        assert_eq!(
            cfg.get("delivery.uploader").unwrap().as_str(),
            Some("s3:hk")
        );
        cfg.set("delivery.s3.hk.bucket", "gig").unwrap();
        assert_eq!(cfg.delivery.s3["hk"].bucket, "gig");
        assert_eq!(
            cfg.set("delivery.s3.hk.access_key", "x")
                .unwrap_err()
                .code(),
            "secrets"
        );
        assert!(cfg.set("general.warranty_days", "soon").is_err());
    }

    #[test]
    fn tui_section_defaults_and_parses() {
        let cfg = Config::parse("").unwrap();
        assert_eq!(cfg.tui, Tui::default());
        assert_eq!(cfg.tui.theme, "auto");
        assert_eq!(cfg.tui.theme_dark, "gig-dark");
        assert_eq!(cfg.tui.theme_light, "gig-light");
        assert_eq!(cfg.tui.light, None);
        assert!(cfg.tui.icons);
        assert_eq!(cfg.tui.refresh_seconds, 2);

        let cfg = Config::parse(
            "[tui]\ntheme_dark = \"nord\"\ntheme_light = \"catppuccin-latte\"\nicons = false\nrefresh_seconds = 0\n",
        )
        .unwrap();
        assert_eq!(cfg.tui.theme, "auto");
        assert_eq!(cfg.tui.theme_dark, "nord");
        assert_eq!(cfg.tui.theme_light, "catppuccin-latte");
        assert!(!cfg.tui.icons);
        assert_eq!(cfg.tui.refresh_seconds, 0);

        // Partial sections keep the other defaults.
        let cfg = Config::parse("[tui]\nrefresh_seconds = 5\n").unwrap();
        assert!(cfg.tui.icons);
        assert_eq!(cfg.tui.refresh_seconds, 5);
    }

    #[test]
    fn an_old_config_with_light_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[tui]\nlight = true\ntheme = \"nord\"\n").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.tui.light, Some(true));
        assert_eq!(cfg.tui.theme, "nord");
        assert_eq!(cfg.tui.theme_light, "gig-light", "light selects nothing");
        // Kept through a save, so gig never drops a key it did not write.
        cfg.save(&path).unwrap();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("light = true\n"));
        // Absent, it stays out of `config show`.
        let shown = toml::Value::try_from(Config::default()).unwrap();
        assert!(shown["tui"].get("light").is_none());
        assert_eq!(shown["tui"]["theme"].as_str(), Some("auto"));
    }

    #[test]
    fn tui_section_refuses_unknown_fields() {
        assert!(Config::parse("[tui]\ncolour = \"dark\"\n").is_err());
        let cfg = Config::parse("[tui]\ntheme = \"nord\"\n").unwrap();
        assert_eq!(cfg.tui.theme, "nord");
        assert!(Config::parse("[tui]\nrefresh_seconds = -1\n").is_err());
    }

    #[test]
    fn tui_env_overrides() {
        let vars: BTreeMap<&str, &str> = [
            ("GIG_TUI_THEME", "nord"),
            ("GIG_TUI_THEME_DARK", "dracula"),
            ("GIG_TUI_THEME_LIGHT", "catppuccin-latte"),
            ("GIG_TUI_ICONS", "false"),
            ("GIG_TUI_REFRESH_SECONDS", "10"),
            ("GIG_TUI_MOUSE", "off"),
        ]
        .into();
        let mut tui = Tui::default();
        tui.apply_overrides(|k| vars.get(k).map(|v| v.to_string()))
            .unwrap();
        assert_eq!(
            tui,
            Tui {
                theme: "nord".into(),
                theme_dark: "dracula".into(),
                theme_light: "catppuccin-latte".into(),
                light: None,
                icons: false,
                refresh_seconds: 10,
                mouse: false,
            }
        );

        // Unset variables leave the values alone; the removed GIG_TUI_LIGHT
        // is not read.
        let mut tui = Tui::default();
        tui.apply_overrides(|k| (k == "GIG_TUI_LIGHT").then(|| "1".to_string()))
            .unwrap();
        assert_eq!(tui, Tui::default());

        let mut tui = Tui::default();
        let err = tui
            .apply_overrides(|k| (k == "GIG_TUI_ICONS").then(|| "maybe".to_string()))
            .unwrap_err();
        assert_eq!(err.code(), "config");
        let err = tui
            .apply_overrides(|k| (k == "GIG_TUI_REFRESH_SECONDS").then(|| "-2".to_string()))
            .unwrap_err();
        assert_eq!(err.code(), "config");
    }

    #[test]
    fn tui_keys_work_with_config_set() {
        let mut cfg = Config::default();
        cfg.set("tui.refresh_seconds", "7").unwrap();
        assert_eq!(cfg.tui.refresh_seconds, 7);
        assert_eq!(cfg.get("tui.theme").unwrap().as_str(), Some("auto"));
        cfg.set("tui.theme", "dracula").unwrap();
        assert_eq!(cfg.tui.theme, "dracula");
        cfg.set("tui.theme", "auto").unwrap();
        assert_eq!(cfg.tui.theme, "auto");
        cfg.set("tui.theme_light", "nord").unwrap();
        assert_eq!(cfg.tui.theme_light, "nord");
        assert_eq!(
            cfg.set("tui.theme_dark", "auto").unwrap_err().code(),
            "invalid_input"
        );
    }

    #[test]
    fn mouse_defaults_on_and_parses() {
        assert!(Config::parse("").unwrap().tui.mouse);
        assert!(!Config::parse("[tui]\nmouse = false\n").unwrap().tui.mouse);
        let mut tui = Tui::default();
        let err = tui
            .apply_overrides(|k| (k == "GIG_TUI_MOUSE").then(|| "sometimes".to_string()))
            .unwrap_err();
        assert_eq!(err.code(), "config");
    }

    #[test]
    fn set_in_file_keeps_comments_and_key_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = "\
# gig config, edited by hand
[tui]
# keep it calm
theme = \"nord\"
refresh_seconds = 5  # seconds

[general]
warranty_days = 15
dev_root = \"/tmp/p\"   # custom order: after warranty_days
";
        std::fs::write(&path, text).unwrap();
        let cfg = Config::set_in_file(&path, "general.warranty_days", "30").unwrap();
        assert_eq!(cfg.general.warranty_days, 30);
        let got = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            got,
            text.replace("warranty_days = 15", "warranty_days = 30")
        );

        // A new key in an existing table goes at its end; the rest is untouched.
        Config::set_in_file(&path, "tui.mouse", "false").unwrap();
        let got = std::fs::read_to_string(&path).unwrap();
        assert!(got.starts_with("# gig config, edited by hand\n[tui]\n# keep it calm\n"));
        assert!(got.contains("refresh_seconds = 5  # seconds\nmouse = false\n"));
        assert!(got.contains("dev_root = \"/tmp/p\"   # custom order"));
        assert!(!Config::load(&path).unwrap().tui.mouse);
        // No stray temp files.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn set_in_file_creates_a_fresh_file_with_the_right_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        Config::set_in_file(&path, "tui.refresh_seconds", "9").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[tui]\nrefresh_seconds = 9\n"
        );
        Config::set_in_file(&path, "delivery.uploader", "s3:bj").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[tui]\nrefresh_seconds = 9\n\n[delivery]\nuploader = \"s3:bj\"\n"
        );
    }

    #[test]
    fn set_in_file_refuses_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = "[general]\nwarranty_days = 15 # days\n";
        std::fs::write(&path, text).unwrap();
        for (key, raw, code) in [
            ("general.warranty_days", "400", "invalid_input"),
            ("tui.refresh_seconds", "-1", "invalid_input"),
            ("general.default_cut_ratio", "2", "invalid_input"),
            ("general.nope", "1", "invalid_input"),
            ("delivery.link_ttl_seconds", "soon", "invalid_input"),
            ("delivery.s3.x.secret_key", "k", "secrets"),
        ] {
            let err = Config::set_in_file(&path, key, raw).unwrap_err();
            assert_eq!(err.code(), code, "{key}={raw}: {err}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn save_edits_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = "# top\n[general]\nwarranty_days = 15 # days\n";
        std::fs::write(&path, text).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.general.warranty_days = 20;
        cfg.save(&path).unwrap();
        let got = std::fs::read_to_string(&path).unwrap();
        assert!(got.starts_with("# top\n[general]\nwarranty_days = 20 # days\n"));
        assert_eq!(Config::load(&path).unwrap(), cfg);
        // Saving again changes nothing.
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), got);
    }

    #[test]
    fn gig_home_puts_everything_under_one_root() {
        let p = Paths::under_root(Path::new("/tmp/gigtest"));
        assert_eq!(p.db_file, PathBuf::from("/tmp/gigtest/data/gig-v2.db"));
        assert_eq!(
            p.secrets_file,
            PathBuf::from("/tmp/gigtest/config/secrets.toml")
        );
    }

    #[test]
    fn a_malformed_v1_config_never_prints_a_secret() {
        let text = "[delivery.s3.main]\nsecret_key = \"FAKE-SECRET-VALUE-123\nbucket = \"b\"\n";
        let e = Config::parse(text).unwrap_err();
        assert_eq!(e.code(), "config");
        let shown = e.to_string();
        assert!(!shown.contains("FAKE-SECRET"), "{shown}");
        assert!(shown.contains("line 2"), "{shown}");
        assert!(!shown.contains('\n'), "{shown}");
    }
}
