//! Package commands: build, check, upload, sent, ls.

use crate::context;
use crate::delivery::{self, UploadOpts, Uploader, UploaderName};
use crate::models::{Channel, Order, OrderStatus, Package, PackageKind, PackageStatus};
use crate::package::{build, validate, Layout};
use crate::repo::{events, orders as repo_orders, packages as repo};
use crate::services::{require_yes, Ctx};
use crate::{clock, Error, Result};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub package: Package,
    pub files: Vec<String>,
    pub zip_sha256: String,
    pub zip_size: u64,
    pub warnings: Vec<String>,
}

fn dev_path(order: &Order) -> Result<PathBuf> {
    if !order.status.is_active() {
        return Err(Error::InvalidState(format!("order is {}", order.status)));
    }
    order
        .dev_path
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| Error::InvalidState("order has no dev_path".into()))
}

fn record_checked(ctx: &Ctx, order: &Order, checked: validate::Checked) -> Result<CheckResult> {
    let now = clock::now();
    let existing = repo::find(
        &ctx.conn,
        order.id,
        checked
            .layout
            .package_dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
    )?;
    // A re-check of an already sent package keeps its sent record only if the zip is unchanged.
    let (status, sent_at, channel, uploader, remote_url, short_url, expires_at) = match &existing {
        Some(p)
            if p.status == PackageStatus::Sent
                && p.zip_sha256.as_deref() == Some(&checked.zip_sha256) =>
        {
            (
                PackageStatus::Sent,
                p.sent_at.clone(),
                p.channel,
                p.uploader.clone(),
                p.remote_url.clone(),
                p.short_url.clone(),
                p.expires_at.clone(),
            )
        }
        _ => (PackageStatus::Checked, None, None, None, None, None, None),
    };
    let package_id = checked
        .layout
        .package_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let package = repo::upsert(
        &ctx.conn,
        &repo::NewPackage {
            order_id: order.id,
            package_id: &package_id,
            kind: checked.kind,
            dir: &checked.layout.package_dir.to_string_lossy(),
            manifest_path: &checked.layout.manifest_path.to_string_lossy(),
            zip_path: &checked.layout.zip_path.to_string_lossy(),
            zip_sha256: Some(&checked.zip_sha256),
            file_count: Some(checked.files.len() as i64),
            status,
            checked_at: Some(&now),
            sent_at: sent_at.as_deref(),
            channel,
            uploader: uploader.as_deref(),
            remote_url: remote_url.as_deref(),
            short_url: short_url.as_deref(),
            expires_at: expires_at.as_deref(),
            created_at: existing
                .as_ref()
                .map(|p| p.created_at.as_str())
                .unwrap_or(&now),
        },
    )?;
    Ok(CheckResult {
        package,
        files: checked.files,
        zip_sha256: checked.zip_sha256,
        zip_size: checked.zip_size,
        warnings: checked.warnings,
    })
}

fn rejected(ctx: &Ctx, order: &Order, package_id: &str, err: Error) -> Error {
    // An empty package directory is a setup slip, not a safety rejection.
    let counts =
        matches!(&err, Error::UnsafePackage(m) if !m.contains("package directory is empty"));
    if counts {
        let _ = events::insert(
            &ctx.conn,
            order.id,
            events::CHECK_REJECTED,
            Some(&format!("{package_id}: {err}")),
            &clock::now(),
        );
    }
    err
}

pub fn build_package(
    ctx: &Ctx,
    key: Option<&str>,
    package_id: &str,
    kind: PackageKind,
    write_manifest: bool,
    client_named: &[String],
) -> Result<CheckResult> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let dev = dev_path(&order)?;
    let checked = build::build(&dev, package_id, kind, write_manifest, client_named)
        .map_err(|e| rejected(ctx, &order, package_id, e))?;
    record_checked(ctx, &order, checked)
}

pub fn check(ctx: &Ctx, key: Option<&str>, package_id: &str) -> Result<CheckResult> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let dev = dev_path(&order)?;
    let checked =
        validate::check(&dev, package_id).map_err(|e| rejected(ctx, &order, package_id, e))?;
    record_checked(ctx, &order, checked)
}

pub fn list(ctx: &Ctx, key: Option<&str>) -> Result<Vec<Package>> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    repo::list_for_order(&ctx.conn, order.id)
}

#[derive(Debug, Serialize)]
pub struct DropResult {
    pub package_id: String,
    /// The database row; None when only files were left on disk.
    pub package: Option<Package>,
    /// What was removed, or on a dry run what would be: the row, then the
    /// package directory, manifest and zip that exist.
    pub removed: Vec<String>,
    pub dry_run: bool,
}

/// Remove a package that was never sent: its row and its files under
/// `delivery/`. A sent package is refused.
pub fn drop_package(
    ctx: &Ctx,
    key: Option<&str>,
    package_id: &str,
    yes: bool,
) -> Result<DropResult> {
    crate::package::rules::validate_package_id(package_id)?;
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let dev = order
        .dev_path
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| Error::InvalidState("order has no dev_path".into()))?;
    let row = repo::find(&ctx.conn, order.id, package_id)?;
    if row
        .as_ref()
        .is_some_and(|p| p.status == PackageStatus::Sent)
    {
        return Err(Error::InvalidState(format!(
            "{package_id} was sent; a sent package is not dropped"
        )));
    }
    let layout = Layout::new(&dev, package_id);
    let on_disk: Vec<&PathBuf> = [&layout.package_dir, &layout.manifest_path, &layout.zip_path]
        .into_iter()
        .filter(|p| std::fs::symlink_metadata(p).is_ok())
        .collect();
    if row.is_none() && on_disk.is_empty() {
        return Err(Error::NotFound(format!("package {package_id}")));
    }
    let mut removed = Vec::new();
    if row.is_some() {
        removed.push(format!("database row {package_id}"));
    }
    removed.extend(on_disk.iter().map(|p| p.display().to_string()));
    if !yes {
        return Ok(DropResult {
            package_id: package_id.to_string(),
            package: row,
            removed,
            dry_run: true,
        });
    }
    for p in on_disk {
        let meta =
            std::fs::symlink_metadata(p).map_err(|e| Error::PathUnavailable(p.clone(), e))?;
        // remove_dir_all follows no symlinks; a symlinked entry is unlinked.
        let res = if meta.is_dir() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        };
        res.map_err(|e| Error::PathUnavailable(p.clone(), e))?;
    }
    if let Some(p) = &row {
        repo::delete(&ctx.conn, p.id)?;
    }
    Ok(DropResult {
        package_id: package_id.to_string(),
        package: row,
        removed,
        dry_run: false,
    })
}

#[derive(Debug, Serialize)]
pub struct SendResult {
    pub package: Package,
    pub order_status: OrderStatus,
    pub url: Option<String>,
    pub short_url: Option<String>,
    pub expires_at: Option<String>,
    /// The uploader used, or the one a dry run would use; left out when
    /// there is none (`sent`, or a dry run with no uploader set).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    /// The Pan Share extraction code, when the uploader returned one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pwd: Option<String>,
    pub size: u64,
    pub dry_run: bool,
    pub warnings: Vec<String>,
    // A send recorded another way while the upload ran is kept; this says
    // so, with the upload's URL, so the upload is not lost from view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_recorded: Option<String>,
}

/// Re-validate and confirm the zip is the one that was checked.
fn ready_to_send(
    ctx: &Ctx,
    order: &Order,
    package_id: &str,
) -> Result<(validate::Checked, Package)> {
    let dev = dev_path(order)?;
    let previous = repo::find(&ctx.conn, order.id, package_id)?
        .ok_or_else(|| Error::NeedsCheck(format!("run gig package check {package_id} first")))?;
    if previous.status == PackageStatus::Legacy {
        return Err(Error::NeedsCheck(format!(
            "{package_id} is a legacy record; build and check it again"
        )));
    }
    // Only `package check` and `build` count rejections (SPEC 5): a send
    // refused here, a dry run above all, writes nothing.
    let checked = validate::check(&dev, package_id)?;
    if previous.zip_sha256.as_deref() != Some(&checked.zip_sha256) {
        return Err(Error::NeedsCheck(format!(
            "{package_id}.zip changed since it was checked; run gig package check again"
        )));
    }
    match (order.status, checked.kind) {
        (OrderStatus::InProgress, _) | (OrderStatus::Paid, _) | (OrderStatus::Delivered, _) => {}
        (OrderStatus::Queued, _) => {
            return Err(Error::InvalidState(
                "order is queued; run gig start first".into(),
            ))
        }
        (s, _) => return Err(Error::InvalidState(format!("order is {s}"))),
    }
    Ok((checked, previous))
}

fn after_send(
    ctx: &Ctx,
    order: &Order,
    kind: PackageKind,
    package_id: &str,
    now: &str,
) -> Result<OrderStatus> {
    match kind {
        PackageKind::Preview => {
            events::insert(
                &ctx.conn,
                order.id,
                events::PREVIEW_SENT,
                Some(package_id),
                now,
            )?;
            Ok(order.status)
        }
        PackageKind::Full => match order.status {
            OrderStatus::InProgress | OrderStatus::Delivered => {
                repo_orders::set_text(&ctx.conn, order.id, "delivered_at", Some(now))?;
                repo_orders::set_status(&ctx.conn, order.id, OrderStatus::Delivered)?;
                Ok(OrderStatus::Delivered)
            }
            OrderStatus::Paid => {
                repo_orders::append_note(
                    &ctx.conn,
                    order.id,
                    now,
                    &format!("warranty revision: {package_id}"),
                )?;
                Ok(OrderStatus::Paid)
            }
            s => Ok(s),
        },
    }
}

/// Everything `upload` checks before touching the network. Lets the CLI fail on
/// a stale check before it even builds an uploader.
pub fn preflight(ctx: &Ctx, key: Option<&str>, package_id: &str) -> Result<()> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    ready_to_send(ctx, &order, package_id).map(|_| ())
}

pub fn object_key(order: &Order, package_id: &str, stamp: &str) -> String {
    format!("{}/{package_id}/{stamp}/{package_id}.zip", order.slug)
}

/// The file an upload through `uploader_name` sends. A Folder Copy of a
/// preview whose files are exactly one `.pdf` copies that PDF from the
/// package directory; every other upload sends the zip.
fn upload_source(checked: &validate::Checked, uploader_name: &str) -> PathBuf {
    let folder = matches!(
        UploaderName::parse(uploader_name),
        Ok(UploaderName::Folder(_))
    );
    if folder && checked.kind == PackageKind::Preview {
        if let [only] = checked.files.as_slice() {
            if only.to_ascii_lowercase().ends_with(".pdf") {
                return checked.layout.package_dir.join(only);
            }
        }
    }
    checked.layout.zip_path.clone()
}

pub fn upload(
    ctx: &Ctx,
    key: Option<&str>,
    package_id: &str,
    yes: bool,
    uploader: &dyn Uploader,
) -> Result<SendResult> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let (checked, previous) = ready_to_send(ctx, &order, package_id)?;
    let source = upload_source(&checked, uploader.name());
    if !yes {
        let size = if source == checked.layout.zip_path {
            checked.zip_size
        } else {
            std::fs::metadata(&source)
                .map_err(|e| Error::PathUnavailable(source.clone(), e))?
                .len()
        };
        return Ok(SendResult {
            package: previous,
            order_status: order.status,
            url: None,
            short_url: None,
            expires_at: None,
            uploader: delivery::output_name(uploader),
            pwd: None,
            size,
            dry_run: true,
            warnings: checked.warnings,
            not_recorded: None,
        });
    }
    require_yes(yes, "upload package")?;
    let channel = UploaderName::parse(uploader.name())?.channel();
    let now = clock::now();
    let result = uploader.upload(
        &source,
        &UploadOpts {
            object_key: Some(object_key(&order, package_id, &clock::now_compact())),
            progress: None,
        },
    )?;
    let expires_at = result
        .expires_at
        .and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok())
        .map(|t| {
            t.replace_nanosecond(0)
                .unwrap()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap()
        });
    // An upload can take minutes, and the order or the package may change
    // meanwhile (a cancel, a payment, a send by hand from the CLI). Both are
    // read again under one write lock, and the record follows what is
    // there now instead of what was there before the upload.
    let recorded = immediate(&ctx.conn, || {
        let order = repo_orders::find_by_id(&ctx.conn, order.id)?;
        let fresh = repo::find(&ctx.conn, order.id, package_id)?.expect("checked above");
        if fresh.sent_at != previous.sent_at {
            let channel = fresh.channel.map_or("hand".to_string(), |c| c.to_string());
            let note = format!(
                "{package_id} was recorded as sent by {channel} meanwhile; this upload is not recorded: {}",
                result.url
            );
            return Ok((fresh, order.status, Some(note)));
        }
        repo::mark_sent(
            &ctx.conn,
            previous.id,
            &repo::Sent {
                sent_at: &now,
                channel,
                uploader: Some(uploader.name()),
                remote_url: Some(&result.url),
                short_url: result.short_url.as_deref(),
                expires_at: expires_at.as_deref(),
            },
        )?;
        let status = after_send(ctx, &order, checked.kind, package_id, &now)?;
        let package = repo::find(&ctx.conn, order.id, package_id)?.expect("just updated");
        Ok((package, status, None))
    })?;
    let (package, order_status, not_recorded) = recorded;
    let mut warnings = checked.warnings;
    warnings.extend(not_recorded.clone());
    Ok(SendResult {
        package,
        order_status,
        url: Some(result.url),
        short_url: result.short_url,
        expires_at,
        uploader: delivery::output_name(uploader),
        pwd: result.pwd,
        size: result.file_size,
        dry_run: false,
        warnings,
        not_recorded,
    })
}

// BEGIN IMMEDIATE takes the write lock at once, so nothing else writes
// between the reads and the writes inside `f`.
fn immediate<T>(conn: &rusqlite::Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f() {
        Ok(v) => {
            conn.execute_batch("COMMIT")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

pub fn sent(
    ctx: &Ctx,
    key: Option<&str>,
    package_id: &str,
    channel: Channel,
    note: Option<&str>,
    yes: bool,
) -> Result<SendResult> {
    if matches!(channel, Channel::Oss | Channel::Pan | Channel::Folder) {
        return Err(Error::InvalidInput(format!(
            "use gig package upload for the {channel} channel"
        )));
    }
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let (checked, previous) = ready_to_send(ctx, &order, package_id)?;
    if !yes {
        return Ok(SendResult {
            package: previous,
            order_status: order.status,
            url: None,
            short_url: None,
            expires_at: None,
            uploader: None,
            pwd: None,
            size: checked.zip_size,
            dry_run: true,
            warnings: checked.warnings,
            not_recorded: None,
        });
    }
    require_yes(yes, "record package as sent")?;
    let now = clock::now();
    repo::mark_sent(
        &ctx.conn,
        previous.id,
        &repo::Sent {
            sent_at: &now,
            channel,
            uploader: None,
            remote_url: None,
            short_url: None,
            expires_at: None,
        },
    )?;
    if let Some(n) = note {
        repo_orders::append_note(
            &ctx.conn,
            order.id,
            &now,
            &format!("sent {package_id} via {channel}: {n}"),
        )?;
    }
    let order_status = after_send(ctx, &order, checked.kind, package_id, &now)?;
    let package = repo::find(&ctx.conn, order.id, package_id)?.expect("just updated");
    Ok(SendResult {
        package,
        order_status,
        url: None,
        short_url: None,
        expires_at: None,
        uploader: None,
        pwd: None,
        size: checked.zip_size,
        dry_run: false,
        warnings: checked.warnings,
        not_recorded: None,
    })
}

pub fn layout_for(order: &Order, package_id: &str) -> Result<Layout> {
    Ok(Layout::new(&dev_path(order)?, package_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery::UploadResult;
    use crate::services::orders::{self, tests::make};
    use std::path::Path;

    struct FakeUploader;
    impl Uploader for FakeUploader {
        fn name(&self) -> &str {
            "s3:fake"
        }
        fn upload(&self, local: &Path, opts: &UploadOpts) -> Result<UploadResult> {
            assert!(opts.object_key.as_deref().unwrap().ends_with(".zip"));
            Ok(UploadResult {
                url: format!(
                    "https://x.test/{}",
                    local.file_name().unwrap().to_string_lossy()
                ),
                short_url: Some("https://go.test/abc".into()),
                expires_at: Some(1_900_000_000),
                provider: "s3:fake".into(),
                file_size: 3,
                pwd: None,
            })
        }
    }

    fn with_package(ctx: &Ctx, slug: &str, pkg: &str) -> Order {
        let o = make(ctx, slug);
        orders::start(ctx, Some(slug)).unwrap();
        let dir = Path::new(o.dev_path.as_ref().unwrap())
            .join("delivery")
            .join(pkg);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manual.pdf"), "pdf").unwrap();
        o
    }

    #[test]
    fn drop_removes_an_unsent_package_and_refuses_a_sent_one() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "dropme", "p-v1");
        let delivery = Path::new(o.dev_path.as_ref().unwrap()).join("delivery");
        let build = |id: &str| {
            build_package(&ctx, Some("dropme"), id, PackageKind::Preview, true, &[]).unwrap()
        };
        build("p-v1");
        let dry = drop_package(&ctx, Some("dropme"), "p-v1", false).unwrap();
        assert!(dry.dry_run && dry.package.is_some());
        assert_eq!(dry.removed.len(), 4, "{:?}", dry.removed);
        assert!(delivery.join("p-v1.zip").exists());
        assert_eq!(list(&ctx, Some("dropme")).unwrap().len(), 1);
        let done = drop_package(&ctx, Some("dropme"), "p-v1", true).unwrap();
        assert!(!done.dry_run);
        assert!(!delivery.join("p-v1").exists());
        assert!(!delivery.join("p-v1.zip").exists());
        assert!(!delivery.join("p-v1.manifest.toml").exists());
        assert!(list(&ctx, Some("dropme")).unwrap().is_empty());
        assert_eq!(
            drop_package(&ctx, Some("dropme"), "p-v1", true)
                .unwrap_err()
                .code(),
            "not_found"
        );
        // sent: refused
        std::fs::create_dir_all(delivery.join("p-v2")).unwrap();
        std::fs::write(delivery.join("p-v2/manual.pdf"), "pdf").unwrap();
        build("p-v2");
        sent(&ctx, Some("dropme"), "p-v2", Channel::Phone, None, true).unwrap();
        assert_eq!(
            drop_package(&ctx, Some("dropme"), "p-v2", true)
                .unwrap_err()
                .code(),
            "invalid_state"
        );
        assert!(delivery.join("p-v2.zip").exists());
    }

    #[test]
    fn build_check_upload_flow() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        with_package(&ctx, "flow", "flow-v1.0.0");
        assert_eq!(
            upload(&ctx, Some("flow"), "flow-v1.0.0", true, &FakeUploader)
                .unwrap_err()
                .code(),
            "needs_check"
        );
        let c = build_package(
            &ctx,
            Some("flow"),
            "flow-v1.0.0",
            PackageKind::Full,
            true,
            &[],
        )
        .unwrap();
        assert_eq!(c.package.status, PackageStatus::Checked);
        assert_eq!(c.files, vec!["manual.pdf"]);
        let dry = upload(&ctx, Some("flow"), "flow-v1.0.0", false, &FakeUploader).unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.package.status, PackageStatus::Checked);
        let sent = upload(&ctx, Some("flow"), "flow-v1.0.0", true, &FakeUploader).unwrap();
        assert_eq!(sent.package.status, PackageStatus::Sent);
        assert_eq!(sent.package.channel, Some(Channel::Oss));
        assert_eq!(sent.short_url.as_deref(), Some("https://go.test/abc"));
        assert_eq!(sent.order_status, OrderStatus::Delivered);
        // re-check keeps the sent record when the zip is unchanged
        let again = check(&ctx, Some("flow"), "flow-v1.0.0").unwrap();
        assert_eq!(again.package.status, PackageStatus::Sent);
    }

    #[test]
    fn changed_zip_needs_new_check() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "chg", "chg-v1");
        build_package(&ctx, Some("chg"), "chg-v1", PackageKind::Full, true, &[]).unwrap();
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/chg-v1");
        std::fs::write(dir.join("manual.pdf"), "changed").unwrap();
        // rebuild zip without recording a check: emulate by building then restoring old sha in db
        build::build(
            dir.parent().unwrap().parent().unwrap(),
            "chg-v1",
            PackageKind::Full,
            false,
            &[],
        )
        .unwrap();
        let e = upload(&ctx, Some("chg"), "chg-v1", true, &FakeUploader).unwrap_err();
        assert_eq!(e.code(), "needs_check");
    }

    #[test]
    fn preview_does_not_change_status_and_records_event() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        with_package(&ctx, "pv", "pv-preview-1");
        build_package(
            &ctx,
            Some("pv"),
            "pv-preview-1",
            PackageKind::Preview,
            true,
            &[],
        )
        .unwrap();
        let s = sent(
            &ctx,
            Some("pv"),
            "pv-preview-1",
            Channel::Phone,
            Some("via gsconnect"),
            true,
        )
        .unwrap();
        assert_eq!(s.order_status, OrderStatus::InProgress);
        assert_eq!(s.package.channel, Some(Channel::Phone));
        assert_eq!(
            events::count(&ctx.conn, s.package.order_id, events::PREVIEW_SENT).unwrap(),
            1
        );
        assert!(sent(&ctx, Some("pv"), "pv-preview-1", Channel::Oss, None, true).is_err());
        assert!(sent(&ctx, Some("pv"), "pv-preview-1", Channel::Pan, None, true).is_err());
        assert!(sent(
            &ctx,
            Some("pv"),
            "pv-preview-1",
            Channel::Folder,
            None,
            true
        )
        .is_err());
    }

    struct PanUploader;
    impl Uploader for PanUploader {
        fn name(&self) -> &str {
            "baidupcs"
        }
        fn upload(&self, _local: &Path, _opts: &UploadOpts) -> Result<UploadResult> {
            Ok(UploadResult {
                url: "https://pan.example.test/s/1x?pwd=ab12".into(),
                short_url: None,
                expires_at: Some(1_900_000_000),
                provider: "baidupcs".into(),
                file_size: 3,
                pwd: Some("ab12".into()),
            })
        }
    }

    #[test]
    fn baidupcs_upload_records_channel_pan_and_returns_pwd() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        with_package(&ctx, "pan", "pan-v1");
        build_package(&ctx, Some("pan"), "pan-v1", PackageKind::Full, true, &[]).unwrap();
        let dry = upload(&ctx, Some("pan"), "pan-v1", false, &PanUploader).unwrap();
        assert_eq!(dry.uploader.as_deref(), Some("baidupcs"));
        let s = upload(&ctx, Some("pan"), "pan-v1", true, &PanUploader).unwrap();
        assert_eq!(s.package.channel, Some(Channel::Pan));
        assert_eq!(s.package.uploader.as_deref(), Some("baidupcs"));
        assert_eq!(s.uploader.as_deref(), Some("baidupcs"));
        assert_eq!(s.pwd.as_deref(), Some("ab12"));
        assert_eq!(s.short_url, None);
    }

    fn folder_uploader(root: &Path) -> (delivery::FolderUploader, PathBuf) {
        let share = root.join("share");
        std::fs::create_dir_all(&share).unwrap();
        let up = delivery::FolderUploader::new(
            "vm",
            &crate::config::Folder {
                path: share.clone(),
            },
        )
        .unwrap();
        (up, share)
    }

    #[test]
    fn folder_copy_of_a_one_pdf_preview_copies_the_pdf() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        with_package(&ctx, "fp", "fp-preview-1");
        build_package(
            &ctx,
            Some("fp"),
            "fp-preview-1",
            PackageKind::Preview,
            true,
            &[],
        )
        .unwrap();
        let (up, share) = folder_uploader(root.path());
        let dry = upload(&ctx, Some("fp"), "fp-preview-1", false, &up).unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.uploader.as_deref(), Some("folder:vm"));
        assert_eq!(dry.size, 3, "the PDF's size, not the zip's");
        assert!(!share.join("fp").exists());
        let s = upload(&ctx, Some("fp"), "fp-preview-1", true, &up).unwrap();
        let copy = std::fs::canonicalize(share.join("fp/manual.pdf")).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"pdf");
        assert!(!share.join("fp/fp-preview-1.zip").exists());
        assert_eq!(s.url.as_deref(), Some(&*copy.to_string_lossy()));
        assert_eq!(s.package.status, PackageStatus::Sent);
        assert_eq!(s.package.channel, Some(Channel::Folder));
        assert_eq!(s.package.uploader.as_deref(), Some("folder:vm"));
        assert_eq!(s.package.remote_url.as_deref(), s.url.as_deref());
        assert_eq!((s.short_url, s.expires_at, s.pwd), (None, None, None));
        assert_eq!(s.order_status, OrderStatus::InProgress);
    }

    #[test]
    fn folder_copy_of_a_full_package_or_a_multi_file_preview_copies_the_zip() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "fz", "fz-v1");
        build_package(&ctx, Some("fz"), "fz-v1", PackageKind::Full, true, &[]).unwrap();
        let (up, share) = folder_uploader(root.path());
        let s = upload(&ctx, Some("fz"), "fz-v1", true, &up).unwrap();
        assert!(share.join("fz/fz-v1.zip").is_file());
        assert!(!share.join("fz/manual.pdf").exists());
        assert_eq!(s.package.channel, Some(Channel::Folder));
        assert_eq!(s.order_status, OrderStatus::Delivered);
        // A preview of two files is a zip too.
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/fz-preview-1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.pdf"), "a").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        build_package(
            &ctx,
            Some("fz"),
            "fz-preview-1",
            PackageKind::Preview,
            true,
            &[],
        )
        .unwrap();
        upload(&ctx, Some("fz"), "fz-preview-1", true, &up).unwrap();
        assert!(share.join("fz/fz-preview-1.zip").is_file());
        assert!(!share.join("fz/a.pdf").exists());
        // So is a preview of one file that is not a PDF.
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/fz-preview-2");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        build_package(
            &ctx,
            Some("fz"),
            "fz-preview-2",
            PackageKind::Preview,
            true,
            &[],
        )
        .unwrap();
        upload(&ctx, Some("fz"), "fz-preview-2", true, &up).unwrap();
        assert!(share.join("fz/fz-preview-2.zip").is_file());
    }

    #[test]
    fn folder_copy_never_overwrites_and_records_nothing_on_refusal() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        with_package(&ctx, "fo", "fo-v1");
        build_package(&ctx, Some("fo"), "fo-v1", PackageKind::Full, true, &[]).unwrap();
        let (up, share) = folder_uploader(root.path());
        std::fs::create_dir_all(share.join("fo")).unwrap();
        std::fs::write(share.join("fo/fo-v1.zip"), "older").unwrap();
        let e = upload(&ctx, Some("fo"), "fo-v1", true, &up).unwrap_err();
        assert_eq!(e.code(), "upload");
        assert!(e.to_string().contains("fo-v1.zip"), "{e}");
        assert_eq!(std::fs::read(share.join("fo/fo-v1.zip")).unwrap(), b"older");
        let row = list(&ctx, Some("fo")).unwrap().remove(0);
        assert_eq!(row.status, PackageStatus::Checked);
    }

    #[test]
    fn unsafe_package_is_recorded_as_rejection() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "bad", "bad-v1");
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/bad-v1");
        std::fs::write(dir.join("id_rsa"), "k").unwrap();
        let e =
            build_package(&ctx, Some("bad"), "bad-v1", PackageKind::Full, true, &[]).unwrap_err();
        assert_eq!(e.code(), "unsafe_package");
        assert_eq!(
            events::count(&ctx.conn, o.id, events::CHECK_REJECTED).unwrap(),
            1
        );
        assert!(repo::find(&ctx.conn, o.id, "bad-v1").unwrap().is_none());
    }

    #[test]
    fn a_refused_send_records_no_rejection() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "dry", "dry-v1");
        build_package(&ctx, Some("dry"), "dry-v1", PackageKind::Full, true, &[]).unwrap();
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/dry-v1");
        std::fs::write(dir.join("extra.txt"), "x").unwrap();
        for _ in 0..3 {
            let e = upload(&ctx, Some("dry"), "dry-v1", false, &FakeUploader).unwrap_err();
            assert_eq!(e.code(), "unsafe_package");
            let e = sent(&ctx, Some("dry"), "dry-v1", Channel::Phone, None, false).unwrap_err();
            assert_eq!(e.code(), "unsafe_package");
            assert_eq!(
                preflight(&ctx, Some("dry"), "dry-v1").unwrap_err().code(),
                "unsafe_package"
            );
        }
        assert_eq!(
            events::count(&ctx.conn, o.id, events::CHECK_REJECTED).unwrap(),
            0
        );
    }

    #[test]
    fn warranty_work_keeps_paid_status() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = with_package(&ctx, "wr", "wr-v1");
        build_package(&ctx, Some("wr"), "wr-v1", PackageKind::Full, true, &[]).unwrap();
        sent(&ctx, Some("wr"), "wr-v1", Channel::Phone, None, true).unwrap();
        orders::paid(&ctx, Some("wr"), None, None, None, None).unwrap();
        let dir = Path::new(o.dev_path.as_ref().unwrap()).join("delivery/wr-v1.1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manual.pdf"), "fixed").unwrap();
        build_package(&ctx, Some("wr"), "wr-v1.1", PackageKind::Full, true, &[]).unwrap();
        let s = sent(&ctx, Some("wr"), "wr-v1.1", Channel::Phone, None, true).unwrap();
        assert_eq!(s.order_status, OrderStatus::Paid);
        let shown = orders::show(&ctx, Some("wr")).unwrap();
        assert!(shown.order.notes.contains("warranty revision: wr-v1.1"));
        assert_eq!(shown.packages.len(), 2);
    }
}
