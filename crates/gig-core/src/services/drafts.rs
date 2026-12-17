//! Pre-order drafts: a notes file in a hidden directory, and a row that outlives it.

use crate::models::{Draft, DraftStatus, ProjectType};
use crate::repo::drafts as repo;
use crate::services::{require_yes, validate_slug, Ctx};
use crate::{clock, templates, Error, Field, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct DraftCreated {
    pub draft: Draft,
    pub notes_path: PathBuf,
}

pub fn new(
    ctx: &Ctx,
    slug: &str,
    title: Option<&str>,
    material_path: Option<&str>,
    project_type: Option<ProjectType>,
) -> Result<DraftCreated> {
    validate_slug(slug)?;
    if crate::repo::orders::find_by_slug(&ctx.conn, slug)?.is_some() {
        return Err(
            Error::InvalidInput(format!("an order named {slug} already exists")).at(Field::Slug),
        );
    }
    let dir = ctx.config.general.drafts_dir().join(slug);
    if dir.exists() {
        return Err(
            Error::InvalidInput(format!("{} already exists", dir.display())).at(Field::Slug),
        );
    }
    let tdir = &ctx.config.general.templates_dir;
    let text = templates::render(
        tdir,
        "NOTES.md.j2",
        &serde_json::json!({
            "slug": slug,
            "title": title,
            "material_path": material_path,
            "project_type": project_type.map(|t| t.as_str()),
            "today": clock::today(),
        }),
    )?;
    std::fs::create_dir_all(&dir).map_err(|e| Error::PathUnavailable(dir.clone(), e))?;
    let notes_path = dir.join("NOTES.md");
    std::fs::write(&notes_path, text).map_err(|e| Error::PathUnavailable(notes_path.clone(), e))?;
    let now = clock::now();
    let draft = repo::insert(
        &ctx.conn,
        &repo::NewDraft {
            slug,
            title,
            material_path,
            project_type,
            notes_dir: &dir.to_string_lossy(),
            status: DraftStatus::Open,
            drop_reason: None,
            notes_snapshot: None,
            promoted_order_id: None,
            created_at: &now,
            closed_at: None,
        },
    )?;
    Ok(DraftCreated { draft, notes_path })
}

pub fn list(ctx: &Ctx, all: bool) -> Result<Vec<Draft>> {
    repo::list(&ctx.conn, all)
}

pub fn open_draft(ctx: &Ctx, slug: &str) -> Result<Draft> {
    let d = repo::find_by_slug(&ctx.conn, slug)?
        .ok_or_else(|| Error::NotFound(format!("draft {slug}")))?;
    if d.status != DraftStatus::Open {
        return Err(Error::InvalidState(format!("draft {slug} is {}", d.status)));
    }
    Ok(d)
}

/// The notes text on disk, if the directory still exists.
pub fn read_notes(draft: &Draft) -> Option<String> {
    std::fs::read_to_string(PathBuf::from(&draft.notes_dir).join("NOTES.md")).ok()
}

#[derive(Debug, Serialize)]
pub struct DropPreview {
    pub draft: Draft,
    pub would_delete: Vec<String>,
    pub dry_run: bool,
}

pub fn drop(ctx: &Ctx, slug: &str, reason: &str, yes: bool) -> Result<DropPreview> {
    let d = open_draft(ctx, slug)?;
    let dir = PathBuf::from(&d.notes_dir);
    let mut would_delete = Vec::new();
    if dir.exists() {
        collect(&dir, &mut would_delete)?;
    }
    if !yes {
        return Ok(DropPreview {
            draft: d,
            would_delete,
            dry_run: true,
        });
    }
    require_yes(yes, "drop draft")?;
    let snapshot = read_notes(&d);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| Error::PathUnavailable(dir.clone(), e))?;
    }
    let d = repo::close(
        &ctx.conn,
        d.id,
        DraftStatus::Dropped,
        Some(reason),
        snapshot.as_deref(),
        None,
        &clock::now(),
    )?;
    Ok(DropPreview {
        draft: d,
        would_delete,
        dry_run: false,
    })
}

/// Where a draft's samples land in the project.
pub const SAMPLES_DIR: &str = "references/draft";

/// What `promote` will move: every draft entry except NOTES.md, as (source, destination).
pub struct Promotion {
    moves: Vec<(PathBuf, PathBuf)>,
}

/// Plan the move of the draft's samples into `<project>/references/draft/`. A name that
/// already exists there is an error, so call this before anything is created or moved.
pub fn plan_promotion(draft: &Draft, project_dir: &Path) -> Result<Promotion> {
    let dir = PathBuf::from(&draft.notes_dir);
    let target = project_dir.join(SAMPLES_DIR);
    let mut moves = Vec::new();
    if dir.is_dir() {
        let mut entries = std::fs::read_dir(&dir)
            .map_err(|e| Error::PathUnavailable(dir.clone(), e))?
            .collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if entry.file_name() == "NOTES.md" {
                continue;
            }
            let dst = target.join(entry.file_name());
            if dst.exists() {
                return Err(Error::InvalidInput(format!(
                    "{} already exists; move or rename it before promoting the draft",
                    dst.display()
                )));
            }
            moves.push((entry.path(), dst));
        }
    }
    Ok(Promotion { moves })
}

/// Called by `orders::new --from-draft`: snapshot notes, move the samples into the project,
/// remove the directory, mark promoted. Returns the files that now live in the project.
pub fn promote(
    ctx: &Ctx,
    draft: &Draft,
    order_id: i64,
    plan: &Promotion,
) -> Result<(Draft, Vec<PathBuf>)> {
    let snapshot = read_notes(draft);
    let mut moved_files = Vec::new();
    for (src, dst) in &plan.moves {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::PathUnavailable(parent.to_path_buf(), e))?;
        }
        super::archive::move_path(src, dst)?;
        collect_paths(dst, &mut moved_files)?;
    }
    let dir = PathBuf::from(&draft.notes_dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| Error::PathUnavailable(dir.clone(), e))?;
    }
    let closed = repo::close(
        &ctx.conn,
        draft.id,
        DraftStatus::Promoted,
        None,
        snapshot.as_deref(),
        Some(order_id),
        &clock::now(),
    )?;
    Ok((closed, moved_files))
}

fn collect_paths(path: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if path.is_dir() {
        let mut entries = std::fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            collect_paths(&e.path(), out)?;
        }
    } else {
        out.push(path.to_path_buf());
    }
    Ok(())
}

fn collect(dir: &std::path::Path, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if p.is_dir() {
            collect(&p, out)?;
        } else {
            out.push(p.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_lifecycle() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let c = new(&ctx, "pdf-rename", Some("PDF"), Some("/mnt/x"), None).unwrap();
        assert!(c.notes_path.is_file());
        assert!(std::fs::read_to_string(&c.notes_path)
            .unwrap()
            .contains("/mnt/x"));
        assert_eq!(list(&ctx, false).unwrap().len(), 1);
        assert!(new(&ctx, "pdf-rename", None, None, None).is_err());

        let preview = drop(&ctx, "pdf-rename", "no budget", false).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.would_delete.len(), 1);
        assert!(c.notes_path.is_file());

        let done = drop(&ctx, "pdf-rename", "no budget", true).unwrap();
        assert!(!done.dry_run);
        assert_eq!(done.draft.status, DraftStatus::Dropped);
        assert!(done.draft.notes_snapshot.unwrap().contains("/mnt/x"));
        assert!(!c.notes_path.exists());
        assert!(list(&ctx, false).unwrap().is_empty());
        assert_eq!(
            drop(&ctx, "pdf-rename", "x", true).unwrap_err().code(),
            "invalid_state"
        );
    }

    // The dashboard shows these under the slug field.
    #[test]
    fn slug_refusals_name_the_slug() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let slug_of = |slug| new(&ctx, slug, None, None, None).unwrap_err().field();
        assert_eq!(slug_of("Bad Slug"), Some(Field::Slug));
        crate::services::orders::tests::make(&ctx, "an-order");
        assert_eq!(slug_of("an-order"), Some(Field::Slug));
        std::fs::create_dir_all(ctx.config.general.drafts_dir().join("on-disk")).unwrap();
        assert_eq!(slug_of("on-disk"), Some(Field::Slug));
        let c = new(&ctx, "row-only", None, None, None).unwrap();
        std::fs::remove_dir_all(c.notes_path.parent().unwrap()).unwrap();
        assert_eq!(slug_of("row-only"), Some(Field::Slug));
    }
}
