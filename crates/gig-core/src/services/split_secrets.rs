//! Move v1 secrets out of config.toml into secrets.toml and rewrite config in v2 layout.

use crate::config::{edit, Config, Paths};
use crate::services::require_yes;
use crate::{secrets, Error, Result};
use serde::Serialize;
use std::path::Path;
use toml_edit::{DocumentMut, Item};

#[derive(Debug, Serialize)]
pub struct SplitReport {
    pub moved: Vec<String>,
    pub dropped: Vec<String>,
    pub config_backup: Option<String>,
    pub dry_run: bool,
}

pub fn split(paths: &Paths, yes: bool) -> Result<SplitReport> {
    let text = std::fs::read_to_string(&paths.config_file)
        .map_err(|e| Error::PathUnavailable(paths.config_file.clone(), e))?;
    let plan = convert(&text)?;
    let changed = plan.config_text != text;
    if !yes || !changed {
        return Ok(SplitReport {
            moved: plan.moved,
            dropped: plan.dropped,
            config_backup: None,
            dry_run: !yes,
        });
    }
    require_yes(yes, "rewrite config")?;
    if !plan.secrets.is_empty() {
        let (_, mut doc) = edit::read_doc(&paths.secrets_file)?;
        for (key, value) in &plan.secrets {
            edit::set_key(&mut doc, key, &toml::Value::String(value.clone()))?;
        }
        secrets::write_file(&paths.secrets_file, &doc.to_string())?;
    }
    let backup = paths.config_file.with_extension("toml.v1");
    std::fs::copy(&paths.config_file, &backup)
        .map_err(|e| Error::PathUnavailable(backup.clone(), e))?;
    private(&backup)?;
    edit::write_atomic(&paths.config_file, &plan.config_text)?;
    Ok(SplitReport {
        moved: plan.moved,
        dropped: plan.dropped,
        config_backup: Some(backup.to_string_lossy().into_owned()),
        dry_run: false,
    })
}

#[cfg(unix)]
fn private(p: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn private(_p: &Path) -> Result<()> {
    Ok(())
}

pub struct Plan {
    /// config.toml after the move, edited in place.
    pub config_text: String,
    /// Dotted secrets.toml keys and their values.
    pub secrets: Vec<(String, String)>,
    pub moved: Vec<String>,
    pub dropped: Vec<String>,
}

// The v1 file is edited in place: only the secret keys go (into
// secrets.toml), `default_uploader` becomes `uploader`, a per-bucket
// `link_ttl_seconds` moves up to [delivery], [pack] is dropped. Every other
// table, value and comment stays as written.
pub fn convert(text: &str) -> Result<Plan> {
    // toml's errors keep the secret lines out of the message.
    let _: toml::Value = toml::from_str(text)?;
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|_| Error::Config("config.toml cannot be parsed".into()))?;
    let mut secrets = Vec::new();
    let mut moved = Vec::new();
    let mut dropped = Vec::new();

    if doc.remove("pack").is_some() {
        dropped.push("pack".into());
    }
    if let Some(d) = doc.get_mut("delivery").and_then(Item::as_table_like_mut) {
        if let Some(old) = d.remove("default_uploader") {
            if !d.contains_key("uploader") {
                d.insert("uploader", old);
            }
        }
        let mut ttl = None;
        if let Some(s3) = d.get_mut("s3").and_then(Item::as_table_like_mut) {
            for (name, bucket) in s3.iter_mut() {
                let Some(b) = bucket.as_table_like_mut() else {
                    continue;
                };
                for key in ["access_key", "secret_key"] {
                    if let Some(v) = b.remove(key) {
                        if let Some(v) = v.as_str().filter(|v| !v.is_empty()) {
                            secrets.push((format!("s3.{name}.{key}"), v.to_string()));
                        }
                        moved.push(format!("delivery.s3.{name}.{key}"));
                    }
                }
                if let Some(v) = b.remove("link_ttl_seconds") {
                    ttl = ttl.or(Some(v));
                }
            }
        }
        if let Some(v) = ttl {
            if !d.contains_key("link_ttl_seconds") {
                d.insert("link_ttl_seconds", v);
            }
        }
        if let Some(sl) = d.get_mut("short_link").and_then(Item::as_table_like_mut) {
            if let Some(v) = sl.remove("token") {
                if let Some(v) = v.as_str().filter(|v| !v.is_empty()) {
                    secrets.push(("short_link.token".into(), v.to_string()));
                }
                moved.push("delivery.short_link.token".into());
            }
        }
    }
    let config_text = doc.to_string();
    // The result must load as a v2 config, or nothing is written.
    Config::parse(&config_text)?;
    Ok(Plan {
        config_text,
        secrets,
        moved,
        dropped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: &str = r#"
[general]
dev_root = "/home/x/dev/partjobs"
archive_root = "/home/x/archive"
default_cut_ratio = 0.6
default_currency = "CNY"

[pack]
default_format = "zip"
extra_ignore = []

[delivery]
default_uploader = "s3:bj"

[delivery.s3.bj]
bucket = "b"
region = "r"
endpoint = "https://s3.example"
access_key = "AKTEST"
secret_key = "SKTEST"
link_ttl_seconds = 604800
path_style = false

[delivery.short_link]
enabled = true
endpoint = "https://go.example/api/links"
token = "TOKTEST"
"#;

    #[test]
    fn converts_and_moves_secrets() {
        let plan = convert(V1).unwrap();
        let cfg = Config::parse(&plan.config_text).unwrap();
        assert_eq!(cfg.delivery.uploader, "s3:bj");
        assert_eq!(cfg.delivery.s3["bj"].bucket, "b");
        assert_eq!(cfg.delivery.link_ttl_seconds, 604800);
        assert!(cfg.delivery.short_link.enabled);
        assert_eq!(plan.moved.len(), 3);
        assert_eq!(plan.dropped, vec!["pack"]);
        assert!(!plan.config_text.contains("AKTEST"));
        let values: Vec<&str> = plan.secrets.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(values, ["AKTEST", "SKTEST", "TOKTEST"]);
    }

    #[test]
    fn everything_else_stays_as_written() {
        let text = "# my gig config\n[general]\ndev_root = \"/w/dev\"   # where jobs live\n\n[delivery]\nuploader = \"folder:vm\"\n\n[delivery.folder.vm]\npath = \"/mnt/vm\"\n\n[delivery.baidupcs]\nbin = \"/opt/bp/baidupcs-go\"\nremote_root = \"/work\"\n\n[tui]\nicons = false\nmouse = false\n";
        let plan = convert(text).unwrap();
        assert!(plan.moved.is_empty() && plan.dropped.is_empty());
        assert_eq!(plan.config_text, text);
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under_root(dir.path());
        paths.ensure_dirs().unwrap();
        std::fs::write(&paths.config_file, text).unwrap();
        let r = split(&paths, true).unwrap();
        assert_eq!(r.config_backup, None, "nothing to move, nothing written");
        assert_eq!(std::fs::read_to_string(&paths.config_file).unwrap(), text);
        assert!(!paths.config_file.with_extension("toml.v1").exists());
        // With a secret to move, only that key goes.
        let v1 = text.replace(
            "[delivery.folder.vm]",
            "[delivery.s3.main]\nbucket = \"b\"\naccess_key = \"AK\"\nsecret_key = \"SK\"\n\n[delivery.folder.vm]",
        );
        std::fs::write(&paths.config_file, &v1).unwrap();
        split(&paths, true).unwrap();
        let after = std::fs::read_to_string(&paths.config_file).unwrap();
        assert_eq!(
            after,
            v1.replace("access_key = \"AK\"\nsecret_key = \"SK\"\n", "")
        );
        let cfg = Config::load(&paths.config_file).unwrap();
        assert_eq!(
            cfg.delivery.folder["vm"].path,
            std::path::PathBuf::from("/mnt/vm")
        );
        assert_eq!(cfg.delivery.baidupcs.remote_root, "/work");
        assert!(!cfg.tui.icons && !cfg.tui.mouse);
        assert_eq!(
            secrets::load_file(&paths.secrets_file).unwrap().s3["main"].secret_key,
            "SK"
        );
    }

    #[test]
    fn split_writes_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under_root(dir.path());
        paths.ensure_dirs().unwrap();
        std::fs::write(&paths.config_file, V1).unwrap();
        let r = split(&paths, false).unwrap();
        assert!(r.dry_run);
        assert!(std::fs::read_to_string(&paths.config_file)
            .unwrap()
            .contains("AKTEST"));
        let r = split(&paths, true).unwrap();
        assert!(!r.dry_run);
        assert!(paths.config_file.with_extension("toml.v1").is_file());
        assert!(!std::fs::read_to_string(&paths.config_file)
            .unwrap()
            .contains("AKTEST"));
        Config::load(&paths.config_file).unwrap();
        assert_eq!(
            secrets::load_file(&paths.secrets_file).unwrap().s3["bj"].access_key,
            "AKTEST"
        );
    }
}
