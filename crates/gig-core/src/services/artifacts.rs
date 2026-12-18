use crate::context;
use crate::delivery::{self, UploadOpts, Uploader};
use crate::models::{Artifact, Order, OrderStatus, PackageKind, PackageStatus};
use crate::package::rules;
use crate::repo::{artifacts as repo, orders as repo_orders, packages as repo_packages};
use crate::services::{require_yes, Ctx};
use crate::{clock, Error, Field, Result};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct ArtifactUpload {
    pub artifact: Option<Artifact>,
    pub local_path: String,
    pub size: u64,
    pub url: Option<String>,
    pub short_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pwd: Option<String>,
    pub dry_run: bool,
    // SPEC 5 gives the data its shape; the envelope's `warnings` carries these.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

pub fn upload(
    ctx: &Ctx,
    key: Option<&str>,
    file: &Path,
    yes: bool,
    uploader: &dyn Uploader,
) -> Result<ArtifactUpload> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    if !order.status.is_active() {
        return Err(Error::InvalidState(format!("order is {}", order.status)));
    }
    let (meta, name, local_path) = check_file(file).map_err(|e| e.at(Field::Path))?;
    if !yes {
        return Ok(ArtifactUpload {
            artifact: None,
            local_path,
            size: meta.len(),
            url: None,
            short_url: None,
            uploader: delivery::output_name(uploader),
            pwd: None,
            dry_run: true,
            warnings: undelivered(ctx, &order)?.into_iter().collect(),
        });
    }
    require_yes(yes, "upload artifact")?;
    let now = clock::now();
    let result = uploader.upload(
        file,
        &UploadOpts {
            object_key: Some(format!(
                "{}/artifacts/{}/{name}",
                order.slug,
                clock::now_compact()
            )),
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
    let artifact = repo::insert(
        &ctx.conn,
        &repo::NewArtifact {
            order_id: order.id,
            local_path: Some(&local_path),
            uploader: Some(uploader.name()),
            remote_url: Some(&result.url),
            short_url: result.short_url.as_deref(),
            expires_at: expires_at.as_deref(),
            uploaded_at: &now,
        },
    )?;
    // The upload can take minutes, and a full package may have gone out
    // meanwhile; the warning follows the order as it is now.
    let order = repo_orders::find_by_id(&ctx.conn, order.id)?;
    Ok(ArtifactUpload {
        artifact: Some(artifact),
        local_path,
        size: result.file_size,
        url: Some(result.url),
        short_url: result.short_url,
        uploader: delivery::output_name(uploader),
        pwd: result.pwd,
        dry_run: false,
        warnings: undelivered(ctx, &order)?.into_iter().collect(),
    })
}

// CONTEXT.md: a Delivery Artifact never replaces the package gate, so an
// order no full Client Package has reached keeps its status, and the
// warning names the commands that do deliver it.
fn undelivered(ctx: &Ctx, order: &Order) -> Result<Option<String>> {
    if !matches!(order.status, OrderStatus::Queued | OrderStatus::InProgress) {
        return Ok(None);
    }
    let full: Vec<_> = repo_packages::list_for_order(&ctx.conn, order.id)?
        .into_iter()
        .filter(|p| p.kind == PackageKind::Full)
        .collect();
    if full.iter().any(|p| p.status == PackageStatus::Sent) {
        return Ok(None);
    }
    let mut steps = Vec::new();
    if order.status == OrderStatus::Queued {
        steps.push(format!("gig start --order {}", order.slug));
    }
    match full
        .iter()
        .rev()
        .find(|p| p.status == PackageStatus::Checked)
    {
        Some(p) => steps.push(format!(
            "gig package upload {} --order {}",
            p.package_id, order.slug
        )),
        None => steps.extend([
            format!(
                "gig package build <package-id> --order {} --kind full --write-manifest",
                order.slug
            ),
            format!("gig package upload <package-id> --order {}", order.slug),
        ]),
    }
    Ok(Some(format!(
        "order stays {}: a delivery artifact does not deliver it; send a full client package ({})",
        order.status,
        steps.join(", then ")
    )))
}

// The file the caller named: its metadata, its name, its absolute path.
fn check_file(file: &Path) -> Result<(std::fs::Metadata, String, String)> {
    let meta = std::fs::symlink_metadata(file)
        .map_err(|e| Error::PathUnavailable(file.to_path_buf(), e))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Error::UnsafePackage(format!(
            "{} is not a regular file",
            file.display()
        )));
    }
    let name = file
        .file_name()
        .ok_or_else(|| Error::InvalidInput("file has no name".into()))?
        .to_string_lossy()
        .into_owned();
    rules::check_path(&name, &[])?;
    let local_path = std::fs::canonicalize(file)?.to_string_lossy().into_owned();
    Ok((meta, name, local_path))
}

pub fn list(ctx: &Ctx, key: Option<&str>) -> Result<Vec<Artifact>> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    repo::list_for_order(&ctx.conn, order.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Folder;
    use crate::delivery::{DryRunUploader, FolderUploader};
    use crate::models::{Channel, Order, OrderStatus, PackageKind};
    use crate::services::{orders, packages};

    // The dashboard shows these under the path field; a closed order is
    // no fault of the path.
    #[test]
    fn file_refusals_name_the_path() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        orders::tests::make(&ctx, "a");
        let dry = DryRunUploader::default();
        let refused = |slug, file: &Path| upload(&ctx, Some(slug), file, false, &dry).unwrap_err();
        let missing = refused("a", &root.path().join("missing.pdf"));
        assert_eq!((missing.code(), missing.field()), ("io", Some(Field::Path)));
        let dir = refused("a", root.path());
        assert_eq!(
            (dir.code(), dir.field()),
            ("unsafe_package", Some(Field::Path))
        );
        let odd = root.path().join("a b.pdf");
        std::fs::write(&odd, "pdf").unwrap();
        let named = refused("a", &odd);
        assert_eq!(
            (named.code(), named.field()),
            ("unsafe_package", Some(Field::Path))
        );
        let fine = root.path().join("fine.pdf");
        std::fs::write(&fine, "pdf").unwrap();
        orders::cancel(&ctx, Some("a"), "gone", true).unwrap();
        let closed = refused("a", &fine);
        assert_eq!((closed.code(), closed.field()), ("invalid_state", None));
    }

    fn package(ctx: &Ctx, order: &Order, id: &str, kind: PackageKind) {
        let dir = Path::new(order.dev_path.as_deref().unwrap())
            .join("delivery")
            .join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manual.pdf"), id).unwrap();
        packages::build_package(ctx, Some(&order.slug), id, kind, true, &[]).unwrap();
    }

    // CONTEXT.md: a Delivery Artifact never replaces the package gate.
    #[test]
    fn an_artifact_says_that_it_does_not_deliver_the_order() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = orders::tests::make(&ctx, "a");
        let file = root.path().join("demo.mp4");
        std::fs::write(&file, "video").unwrap();
        let dry = DryRunUploader::default();
        let warned = || {
            upload(&ctx, Some("a"), &file, false, &dry)
                .unwrap()
                .warnings
        };
        let build = "gig package build <package-id> --order a --kind full --write-manifest, then gig package upload <package-id> --order a";
        assert_eq!(
            warned(),
            [format!(
                "order stays queued: a delivery artifact does not deliver it; send a full client package (gig start --order a, then {build})"
            )]
        );
        orders::start(&ctx, Some("a")).unwrap();
        assert_eq!(
            warned(),
            [format!(
                "order stays in_progress: a delivery artifact does not deliver it; send a full client package ({build})"
            )]
        );
        // A preview delivers nothing either, sent or not.
        package(&ctx, &o, "a-preview", PackageKind::Preview);
        packages::sent(&ctx, Some("a"), "a-preview", Channel::Phone, None, true).unwrap();
        assert_eq!(warned().len(), 1);
        // A checked full package is the one to send.
        package(&ctx, &o, "a-v1", PackageKind::Full);
        assert_eq!(
            warned(),
            ["order stays in_progress: a delivery artifact does not deliver it; send a full client package (gig package upload a-v1 --order a)"]
        );
        // The upload itself says the same.
        let share = root.path().join("vm");
        std::fs::create_dir(&share).unwrap();
        let vm = FolderUploader::new("vm", &Folder { path: share }).unwrap();
        let done = upload(&ctx, Some("a"), &file, true, &vm).unwrap();
        assert!(done.artifact.is_some());
        assert_eq!(done.warnings, warned());
        // Sent, the full package delivered the order; a revision started
        // after it has its delivery already.
        packages::sent(&ctx, Some("a"), "a-v1", Channel::Phone, None, true).unwrap();
        assert!(warned().is_empty());
        assert_eq!(
            orders::start(&ctx, Some("a")).unwrap().status,
            OrderStatus::InProgress
        );
        assert!(warned().is_empty());
        // The warning stays out of the data: the envelope carries it.
        let json =
            serde_json::to_value(upload(&ctx, Some("a"), &file, false, &dry).unwrap()).unwrap();
        assert!(json.get("warnings").is_none(), "{json}");
    }
}
