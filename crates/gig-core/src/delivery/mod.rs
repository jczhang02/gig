//! Uploader trait, short links, and the backends: S3 (ported from v1;
//! credentials arrive through `secrets::ResolvedS3`), baidupcs (the
//! baidupcs-go Baidu Netdisk CLI as a subprocess), and folder (a copy into
//! a directory such as a VM shared folder).

pub mod baidupcs;
pub mod folder;
pub mod progress;
pub mod s3;
mod subprocess;

pub use baidupcs::BaidupcsUploader;
pub use folder::FolderUploader;
pub use progress::WithProgress;
pub use s3::S3Uploader;

use crate::config::{Config, Delivery, Paths};
use crate::models::Channel;
use crate::secrets;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Upload progress callback: `(bytes sent, total bytes)`.
pub type Progress = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[derive(Clone, Default)]
pub struct UploadOpts {
    /// Backend object key; the local basename when None.
    pub object_key: Option<String>,
    /// Called by the uploader as bytes go out: S3 after each multipart part,
    /// or once when a single PUT has finished; baidupcs at each progress
    /// line of baidupcs-go and at the end. The CLI and the TUI pass one for
    /// every real upload.
    pub progress: Option<Progress>,
}

impl UploadOpts {
    /// Report progress when a callback is set.
    pub fn report(&self, sent: u64, total: u64) {
        if let Some(p) = &self.progress {
            p(sent, total);
        }
    }
}

impl fmt::Debug for UploadOpts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadOpts")
            .field("object_key", &self.object_key)
            .field("progress", &self.progress.as_ref().map(|_| ".."))
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct UploadResult {
    pub url: String,
    /// The shortened link, when a short linker ran.
    pub short_url: Option<String>,
    /// Unix seconds.
    pub expires_at: Option<i64>,
    pub provider: String,
    pub file_size: u64,
    /// The extraction code of a Pan Share, also embedded in `url`.
    pub pwd: Option<String>,
}

pub trait Uploader: Send + Sync {
    fn name(&self) -> &str;
    fn upload(&self, local: &Path, opts: &UploadOpts) -> Result<UploadResult>;
}

pub trait ShortLinker: Send + Sync {
    fn shorten(&self, long_url: &str, ttl_seconds: Option<u32>) -> Result<String>;
}

pub struct ShorteningUploader {
    inner: Box<dyn Uploader>,
    short_linker: Box<dyn ShortLinker>,
}

impl ShorteningUploader {
    pub fn new(inner: Box<dyn Uploader>, short_linker: Box<dyn ShortLinker>) -> Self {
        Self {
            inner,
            short_linker,
        }
    }
}

impl Uploader for ShorteningUploader {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn upload(&self, local: &Path, opts: &UploadOpts) -> Result<UploadResult> {
        let mut result = self.inner.upload(local, opts)?;
        let ttl = ttl_from_expiry(result.expires_at);
        result.short_url = Some(self.short_linker.shorten(&result.url, ttl)?);
        Ok(result)
    }
}

fn ttl_from_expiry(expires_at: Option<i64>) -> Option<u32> {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    u32::try_from(expires_at?.checked_sub(now)?).ok()
}

#[derive(Clone)]
pub struct HttpShortLinker {
    endpoint: String,
    token: String,
    agent: ureq::Agent,
}

#[derive(Debug, Serialize)]
struct ShortLinkCreateRequest<'a> {
    url: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl_seconds: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ShortLinkCreateResponse {
    short_url: String,
}

impl HttpShortLinker {
    pub fn new(endpoint: String, token: String) -> Result<Self> {
        if endpoint.trim().is_empty() {
            return Err(Error::Config("short link endpoint is empty".into()));
        }
        if token.trim().is_empty() {
            return Err(Error::Secrets("short link token is empty".into()));
        }
        validate_https_or_loopback_url(&endpoint, "short link endpoint")?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .build();
        Ok(Self {
            endpoint,
            token,
            agent,
        })
    }
}

impl ShortLinker for HttpShortLinker {
    fn shorten(&self, long_url: &str, ttl_seconds: Option<u32>) -> Result<String> {
        let auth = format!("Bearer {}", self.token);
        let response: ShortLinkCreateResponse = self
            .agent
            .post(&self.endpoint)
            .set("Authorization", &auth)
            .send_json(ShortLinkCreateRequest {
                url: long_url,
                ttl_seconds,
            })
            .map_err(|e| Error::Upload(format!("short link request failed: {e}")))?
            .into_json()
            .map_err(|e| Error::Upload(format!("short link response invalid: {e}")))?;
        if response.short_url.trim().is_empty() {
            return Err(Error::Upload(
                "short link response missing short_url".into(),
            ));
        }
        validate_https_or_loopback_url(&response.short_url, "short link response short_url")?;
        Ok(response.short_url)
    }
}

/// The configured default uploader (`delivery.uploader`); see
/// [`uploader_by_name`].
pub fn configured_uploader(config: &Config, paths: &Paths) -> Result<Box<dyn Uploader>> {
    uploader_by_name(config, paths, &config.delivery.uploader)
}

/// An uploader's name. Its text form (`baidupcs`, `s3:<name>` for a
/// `[delivery.s3.<name>]` table, or `folder:<name>` for a
/// `[delivery.folder.<name>]` table) is what `delivery.uploader` and
/// `--uploader` hold. The database column is text, so rows written by
/// earlier uploaders (`bdpan`) stay readable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploaderName {
    Baidupcs,
    S3(String),
    Folder(String),
}

impl UploaderName {
    /// Read the text form. Anything else, also "", is a config error.
    pub fn parse(name: &str) -> Result<Self> {
        if name == baidupcs::NAME {
            return Ok(Self::Baidupcs);
        }
        if let Some(s3) = name.strip_prefix("s3:").filter(|n| !n.is_empty()) {
            return Ok(Self::S3(s3.to_string()));
        }
        if let Some(f) = name.strip_prefix(folder::PREFIX).filter(|n| !n.is_empty()) {
            return Ok(Self::Folder(f.to_string()));
        }
        Err(Error::Config(if name.is_empty() {
            "no uploader is set (delivery.uploader is empty); use baidupcs, s3:<name> or folder:<name>"
                .into()
        } else {
            format!("unknown uploader {name:?}; use baidupcs, s3:<name> or folder:<name>")
        }))
    }

    /// The channel an upload through this uploader records.
    pub fn channel(&self) -> Channel {
        match self {
            Self::Baidupcs => Channel::Pan,
            Self::S3(_) => Channel::Oss,
            Self::Folder(_) => Channel::Folder,
        }
    }
}

// A Folder Copy holds a path where other uploads hold a link (CONTEXT.md),
// and the CLI, the dashboard and the upload service each ask which one a
// stored uploader name made; one rule keeps their answers the same.
pub fn is_folder_uploader(name: &str) -> bool {
    matches!(UploaderName::parse(name), Ok(UploaderName::Folder(_)))
}

impl fmt::Display for UploaderName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Baidupcs => f.write_str(baidupcs::NAME),
            Self::S3(name) => write!(f, "s3:{name}"),
            Self::Folder(name) => write!(f, "{}{name}", folder::PREFIX),
        }
    }
}

/// Check that `name` is an uploader the config can build, without building
/// it or running anything: an `s3:<name>` also needs its
/// `[delivery.s3.<name>]` table, a `folder:<name>` its
/// `[delivery.folder.<name>]` table. Anything else is a config error.
pub fn check_uploader_name(config: &Config, name: &str) -> Result<UploaderName> {
    let parsed = UploaderName::parse(name)?;
    match &parsed {
        UploaderName::S3(s3) => {
            config.s3_table(s3)?;
        }
        UploaderName::Folder(f) => {
            config.folder_table(f)?;
        }
        UploaderName::Baidupcs => {}
    }
    Ok(parsed)
}

/// Stands in for the uploader of a dry run (`yes = false`), which checks
/// everything an upload would check and uploads nothing. Its
/// [`name`](Uploader::name) is the uploader a real run would use, or ""
/// when none is set ([`DryRunUploader::default`]).
#[derive(Debug, Default)]
pub struct DryRunUploader {
    name: String,
}

impl DryRunUploader {
    /// The dry run of an upload through `name` (`--uploader`, else
    /// `delivery.uploader`), checked as a real run checks it
    /// ([`check_uploader_name`]); "" names no uploader. A baidupcs-go
    /// binary that does not resolve, or a folder whose path is not a
    /// directory, is the same config error a real run gives.
    pub fn new(config: &Config, name: &str) -> Result<Self> {
        if name.is_empty() {
            return Ok(Self::default());
        }
        let parsed = check_uploader_name(config, name)?;
        match &parsed {
            UploaderName::Baidupcs if !subprocess::bin_resolves(&config.delivery.baidupcs.bin) => {
                return Err(baidupcs::not_found(&config.delivery.baidupcs.bin));
            }
            UploaderName::Folder(f) => folder::check_root(f, config.folder_table(f)?)?,
            _ => {}
        }
        Ok(Self {
            name: parsed.to_string(),
        })
    }
}

impl Uploader for DryRunUploader {
    fn name(&self) -> &str {
        &self.name
    }

    fn upload(&self, _local: &Path, _opts: &UploadOpts) -> Result<UploadResult> {
        Err(Error::Upload("a dry run uploads nothing".into()))
    }
}

/// The name of `uploader` for command output: None for a dry run that
/// names no uploader.
pub(crate) fn output_name(uploader: &dyn Uploader) -> Option<String> {
    Some(uploader.name())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

/// Build the uploader called `name` (see [`check_uploader_name`]). Only S3
/// is wrapped with the short linker (when short links are enabled); a Pan
/// Share and a Folder Copy are never shortened.
pub fn uploader_by_name(config: &Config, paths: &Paths, name: &str) -> Result<Box<dyn Uploader>> {
    let s3_name = match check_uploader_name(config, name)? {
        UploaderName::Baidupcs => return Ok(Box::new(BaidupcsUploader::new(&config.delivery))),
        UploaderName::Folder(f) => {
            return Ok(Box::new(FolderUploader::new(&f, config.folder_table(&f)?)?))
        }
        UploaderName::S3(s3) => s3,
    };
    let resolved = secrets::resolve_s3_named(config, paths, &s3_name)?;
    let s3 = S3Uploader::new(&resolved)?;
    match secrets::resolve_short_link_token(config, paths)? {
        Some(token) => {
            let linker = HttpShortLinker::new(config.delivery.short_link.endpoint.clone(), token)?;
            Ok(Box::new(ShorteningUploader::new(
                Box::new(s3),
                Box::new(linker),
            )))
        }
        None => Ok(Box::new(s3)),
    }
}

/// The uploaders an upload can switch between (the TUI's `Tab`), in that
/// order: `baidupcs` when `delivery.uploader` names it,
/// `[delivery.baidupcs]` changes its defaults, or its binary resolves; then
/// `s3:<name>` for each `[delivery.s3.<name>]` table, then `folder:<name>`
/// for each `[delivery.folder.<name>]` table.
pub fn uploader_choices(delivery: &Delivery) -> Vec<UploaderName> {
    uploader_choices_with(delivery, subprocess::bin_resolves)
}

/// [`uploader_choices`] with the binary lookup passed in.
fn uploader_choices_with(
    delivery: &Delivery,
    resolves: impl Fn(&str) -> bool,
) -> Vec<UploaderName> {
    let baidupcs = UploaderName::parse(&delivery.uploader).ok() == Some(UploaderName::Baidupcs)
        || delivery.baidupcs != crate::config::Baidupcs::default()
        || resolves(&delivery.baidupcs.bin);
    baidupcs
        .then_some(UploaderName::Baidupcs)
        .into_iter()
        .chain(delivery.s3.keys().cloned().map(UploaderName::S3))
        .chain(delivery.folder.keys().cloned().map(UploaderName::Folder))
        .collect()
}

pub(crate) fn validate_https_or_loopback_url(value: &str, label: &str) -> Result<()> {
    validate_https_or_allowed_http_url(value, label, false)
}

pub(crate) fn validate_https_or_allowed_http_url(
    value: &str,
    label: &str,
    allow_insecure_http: bool,
) -> Result<()> {
    let parsed = ParsedUrl::parse(value, label)?;
    if parsed.scheme.eq_ignore_ascii_case("https") {
        return Ok(());
    }
    if parsed.scheme.eq_ignore_ascii_case("http")
        && (allow_insecure_http || is_loopback_authority(parsed.authority))
    {
        return Ok(());
    }
    Err(Error::Config(format!(
        "{label} must use https:// unless it targets loopback or insecure HTTP is explicitly enabled"
    )))
}

struct ParsedUrl<'a> {
    scheme: &'a str,
    authority: &'a str,
}

impl<'a> ParsedUrl<'a> {
    fn parse(value: &'a str, label: &str) -> Result<Self> {
        let value = value.trim();
        if value.is_empty() || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(Error::Config(format!("{label} must be a valid URL")));
        }
        let Some((scheme, rest)) = value.split_once("://") else {
            return Err(Error::Config(format!("{label} must include a URL scheme")));
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if scheme.is_empty() || authority.is_empty() || host_from_authority(authority).is_empty() {
            return Err(Error::Config(format!("{label} must include a URL host")));
        }
        Ok(Self { scheme, authority })
    }
}

fn is_loopback_authority(authority: &str) -> bool {
    let host = host_from_authority(authority);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn host_from_authority(authority: &str) -> &str {
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(rest) = host_port.strip_prefix('[') {
        return rest.split(']').next().unwrap_or_default();
    }
    host_port.split(':').next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;

    struct StaticUploader;

    impl Uploader for StaticUploader {
        fn name(&self) -> &str {
            "test:s3"
        }
        fn upload(&self, _local: &Path, _opts: &UploadOpts) -> Result<UploadResult> {
            Ok(UploadResult {
                url: "https://s3.example.test/long?signature=abc".into(),
                short_url: None,
                expires_at: Some(OffsetDateTime::now_utc().unix_timestamp() + 3600),
                provider: "test:s3".into(),
                file_size: 123,
                pwd: None,
            })
        }
    }

    struct StaticLinker;

    impl ShortLinker for StaticLinker {
        fn shorten(&self, _long_url: &str, ttl: Option<u32>) -> Result<String> {
            assert!(ttl.is_some_and(|t| t > 3000 && t <= 3600));
            Ok("https://go.example.test/a1b2".into())
        }
    }

    #[test]
    fn shortening_uploader_keeps_long_url_and_adds_short() {
        let u = ShorteningUploader::new(Box::new(StaticUploader), Box::new(StaticLinker));
        let r = u
            .upload(&PathBuf::from("x.zip"), &UploadOpts::default())
            .unwrap();
        assert_eq!(r.url, "https://s3.example.test/long?signature=abc");
        assert_eq!(r.short_url.as_deref(), Some("https://go.example.test/a1b2"));
        assert_eq!(r.file_size, 123);
    }

    struct ReportingUploader;

    impl Uploader for ReportingUploader {
        fn name(&self) -> &str {
            "test:progress"
        }
        fn upload(&self, local: &Path, opts: &UploadOpts) -> Result<UploadResult> {
            opts.report(1, 2);
            opts.report(2, 2);
            StaticUploader.upload(local, opts)
        }
    }

    #[test]
    fn progress_reaches_the_inner_uploader() {
        use std::sync::Mutex;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let opts = UploadOpts {
            object_key: None,
            progress: Some(Arc::new(move |sent, total| {
                sink.lock().unwrap().push((sent, total))
            })),
        };
        let u = ShorteningUploader::new(Box::new(ReportingUploader), Box::new(StaticLinker));
        u.upload(&PathBuf::from("x.zip"), &opts).unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![(1, 2), (2, 2)]);
        // Without a callback, reporting is a no-op.
        UploadOpts::default().report(1, 1);
        assert!(format!("{opts:?}").contains("progress: Some"));
    }

    fn config_with_s3_and_short_links(dir: &Path) -> (Config, Paths) {
        let paths = Paths::under_root(dir);
        let mut cfg = Config::default();
        cfg.delivery.uploader = "s3:default".into();
        for name in ["default", "hk"] {
            cfg.delivery.s3.insert(
                name.into(),
                crate::config::S3 {
                    bucket: "b".into(),
                    region: "r".into(),
                    endpoint: "https://s3.example.test".into(),
                    ..Default::default()
                },
            );
        }
        cfg.delivery.short_link.enabled = true;
        cfg.delivery.short_link.endpoint = "https://go.example.test/api".into();
        (cfg, paths)
    }

    fn by_name_err(cfg: &Config, paths: &Paths, name: &str) -> Error {
        match uploader_by_name(cfg, paths, name) {
            Ok(u) => panic!("{name} should be refused, built {}", u.name()),
            Err(e) => e,
        }
    }

    #[test]
    fn dry_run_needs_the_baidupcs_binary_to_resolve() {
        let mut cfg = Config::default();
        cfg.delivery.baidupcs.bin = "/nonexistent-gig-dir/baidupcs-go".into();
        let err = DryRunUploader::new(&cfg, "baidupcs").unwrap_err();
        assert_eq!(err.code(), "config");
        assert!(err.to_string().contains("not found"), "{err}");
        assert!(err.to_string().contains("delivery.baidupcs.bin"), "{err}");
        cfg.delivery.baidupcs.bin = "sh".into();
        assert_eq!(
            DryRunUploader::new(&cfg, "baidupcs").unwrap().name(),
            "baidupcs"
        );
    }

    #[test]
    fn baidupcs_is_built_without_short_link_secrets_and_never_shortened() {
        let dir = tempfile::tempdir().unwrap();
        // Short links on, but no token and no S3 keys anywhere.
        let (mut cfg, paths) = config_with_s3_and_short_links(dir.path());
        cfg.delivery.baidupcs.bin = "/nonexistent-gig-dir/baidupcs-go".into();
        let u = uploader_by_name(&cfg, &paths, "baidupcs").unwrap();
        assert_eq!(u.name(), "baidupcs");
        // The missing binary is the uploader's own config error.
        let local = dir.path().join("x.zip");
        std::fs::write(&local, b"x").unwrap();
        let err = u.upload(&local, &UploadOpts::default()).unwrap_err();
        assert_eq!(err.code(), "config", "{err}");
        assert!(err.to_string().contains("delivery.baidupcs.bin"), "{err}");
    }

    #[test]
    fn s3_by_name_overrides_the_configured_default() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, paths) = config_with_s3_and_short_links(dir.path());
        cfg.delivery.short_link.enabled = false;
        secrets::write_file(
            &paths.secrets_file,
            "[s3.hk]\naccess_key = \"AK\"\nsecret_key = \"SK\"\n",
        )
        .unwrap();
        assert_eq!(
            uploader_by_name(&cfg, &paths, "s3:hk").unwrap().name(),
            "s3:hk"
        );
        // The default has no keys: still the secrets error it always was.
        assert_eq!(
            match configured_uploader(&cfg, &paths) {
                Ok(_) => panic!("s3:default has no keys"),
                Err(e) => e.code(),
            },
            "secrets"
        );
        // S3 still needs the short link token when short links are on.
        cfg.delivery.short_link.enabled = true;
        assert_eq!(by_name_err(&cfg, &paths, "s3:hk").code(), "secrets");
    }

    #[test]
    fn uploader_choices_list_baidupcs_when_named_or_found_then_each_s3_table() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, _) = config_with_s3_and_short_links(dir.path());
        let found = |_: &str| true;
        let missing = |_: &str| false;
        // The choices as text, the way the TUI shows them.
        fn uploader_choices_with(d: &Delivery, resolves: impl Fn(&str) -> bool) -> Vec<String> {
            super::uploader_choices_with(d, resolves)
                .iter()
                .map(ToString::to_string)
                .collect()
        }
        // Default baidupcs settings, binary not found, not the default: S3 only.
        assert_eq!(
            uploader_choices_with(&cfg.delivery, missing),
            ["s3:default", "s3:hk"]
        );
        // Found on PATH (or as the configured path): baidupcs comes first.
        assert_eq!(
            uploader_choices_with(&cfg.delivery, found),
            ["baidupcs", "s3:default", "s3:hk"]
        );
        // Named as the default, or configured in [delivery.baidupcs]:
        // offered even when not found, so the upload says why it fails.
        let mut named = cfg.delivery.clone();
        named.uploader = "baidupcs".into();
        assert_eq!(
            uploader_choices_with(&named, missing),
            ["baidupcs", "s3:default", "s3:hk"]
        );
        let mut table = cfg.delivery.clone();
        table.baidupcs.remote_root = "/deliveries".into();
        assert_eq!(uploader_choices_with(&table, missing)[0], "baidupcs");
        // The lookup is asked about the configured binary name.
        let asked = std::cell::RefCell::new(Vec::new());
        uploader_choices_with(&cfg.delivery, |b: &str| {
            asked.borrow_mut().push(b.to_string());
            false
        });
        assert_eq!(asked.into_inner(), ["baidupcs-go"]);
        // Nothing configured, nothing found.
        assert!(uploader_choices_with(&Config::default().delivery, missing).is_empty());
    }

    #[test]
    fn uploader_names_round_trip_and_pick_the_channel() {
        for (text, name, channel) in [
            ("baidupcs", UploaderName::Baidupcs, Channel::Pan),
            (
                "s3:aliyun-bj",
                UploaderName::S3("aliyun-bj".into()),
                Channel::Oss,
            ),
            (
                "folder:vm",
                UploaderName::Folder("vm".into()),
                Channel::Folder,
            ),
        ] {
            assert_eq!(UploaderName::parse(text).unwrap(), name);
            assert_eq!(name.to_string(), text);
            assert_eq!(name.channel(), channel);
        }
        for text in [
            "",
            "s3:",
            "folder:",
            "nope",
            "baidupcs:x",
            "BAIDUPCS",
            "baidupcs-go",
            "Baidupcs",
        ] {
            let err = UploaderName::parse(text).unwrap_err();
            assert_eq!(err.code(), "config", "{text}");
            assert!(
                err.to_string()
                    .contains("use baidupcs, s3:<name> or folder:<name>"),
                "{err}"
            );
        }
    }

    #[test]
    fn only_a_folder_uploader_name_makes_a_folder_copy() {
        for name in ["folder:vm", "folder:共享"] {
            assert!(is_folder_uploader(name), "{name}");
        }
        // `folder:` names no table, so nothing was ever copied through it.
        for name in ["", "folder:", "folder", "baidupcs", "s3:folder", "bdpan"] {
            assert!(!is_folder_uploader(name), "{name}");
        }
    }

    fn config_with_folder(dir: &Path, mounted: bool) -> (Config, Paths, PathBuf) {
        let (mut cfg, paths) = config_with_s3_and_short_links(dir);
        let share = dir.join("virtiofs");
        if mounted {
            std::fs::create_dir(&share).unwrap();
        }
        cfg.delivery.folder.insert(
            "vm".into(),
            crate::config::Folder {
                path: share.clone(),
            },
        );
        (cfg, paths, share)
    }

    #[test]
    fn folder_uploader_needs_its_table_and_a_mounted_path_and_is_never_shortened() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, paths, share) = config_with_folder(dir.path(), true);
        // Short links are on and there is no token: a folder copy ignores them.
        let u = uploader_by_name(&cfg, &paths, "folder:vm").unwrap();
        assert_eq!(u.name(), "folder:vm");
        assert_eq!(
            DryRunUploader::new(&cfg, "folder:vm").unwrap().name(),
            "folder:vm"
        );
        assert_eq!(by_name_err(&cfg, &paths, "folder:other").code(), "config");
        assert_eq!(
            DryRunUploader::new(&cfg, "folder:other")
                .unwrap_err()
                .code(),
            "config"
        );
        std::fs::remove_dir(&share).unwrap();
        assert_eq!(by_name_err(&cfg, &paths, "folder:vm").code(), "config");
        let err = DryRunUploader::new(&cfg, "folder:vm").unwrap_err();
        assert_eq!(err.code(), "config");
        assert!(err.to_string().contains("virtiofs"), "{err}");
    }

    #[test]
    fn uploader_choices_end_with_the_folder_tables() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, _, _) = config_with_folder(dir.path(), true);
        let shown: Vec<String> = uploader_choices_with(&cfg.delivery, |_| false)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(shown, ["s3:default", "s3:hk", "folder:vm"]);
    }

    #[test]
    fn unknown_uploader_names_are_config_errors() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, paths) = config_with_s3_and_short_links(dir.path());
        for name in ["", "nope", "s3:", "s3:missing", "baidupcs:work", "BAIDUPCS"] {
            assert_eq!(by_name_err(&cfg, &paths, name).code(), "config", "{name}");
        }
        assert!(by_name_err(&cfg, &paths, "nope")
            .to_string()
            .contains("baidupcs, s3:<name> or folder:<name>"));
    }

    #[test]
    fn short_linker_rejects_plain_http_and_bad_urls() {
        assert!(HttpShortLinker::new("http://example.com/api".into(), "t".into()).is_err());
        for e in ["https://", "https:// bad.example", "go.example.test/api"] {
            assert!(HttpShortLinker::new(e.into(), "t".into()).is_err(), "{e}");
        }
        let err = match HttpShortLinker::new("https://go.example.test/api".into(), " ".into()) {
            Ok(_) => panic!("empty token should be rejected"),
            Err(e) => e,
        };
        assert_eq!(err.code(), "secrets");
    }

    #[test]
    fn short_linker_posts_bearer_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/api/links", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let body = r#"{"short_url":"https://go.example.test/a1b2c3d4"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
            String::from_utf8(request).unwrap()
        });
        let linker = HttpShortLinker::new(endpoint, "secret-token".into()).unwrap();
        let short = linker
            .shorten("https://s3.example.test/long?sig=1", Some(3600))
            .unwrap();
        let request = server.join().unwrap();
        assert_eq!(short, "https://go.example.test/a1b2c3d4");
        assert!(request.starts_with("POST /api/links HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret-token"));
        assert!(request.contains(r#""ttl_seconds":3600"#));
    }

    #[test]
    fn short_linker_rejects_insecure_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/api/links", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).unwrap();
            let body = r#"{"short_url":"http://example.com/not-ok"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let linker = HttpShortLinker::new(endpoint, "t".into()).unwrap();
        assert!(linker.shorten("https://s3.example.test/x", None).is_err());
        server.join().unwrap();
    }
}
