//! Single files shared outside a package.

use crate::context;
use crate::delivery::{self, UploadOpts, Uploader};
use crate::models::Artifact;
use crate::package::rules;
use crate::repo::artifacts as repo;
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
    /// The uploader used, or the one a dry run would use; left out when a
    /// dry run has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    /// The Pan Share extraction code, when the uploader returned one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pwd: Option<String>,
    pub dry_run: bool,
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
    Ok(ArtifactUpload {
        artifact: Some(artifact),
        local_path,
        size: result.file_size,
        url: Some(result.url),
        short_url: result.short_url,
        uploader: delivery::output_name(uploader),
        pwd: result.pwd,
        dry_run: false,
    })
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
    use crate::delivery::DryRunUploader;
    use crate::services::orders;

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
}
