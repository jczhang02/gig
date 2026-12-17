//! Consistency checks over paths, packages, project files, config and secrets.

use crate::config::Delivery;
use crate::delivery::{self, BaidupcsUploader, UploaderName};
use crate::models::{OrderStatus, PackageStatus};
use crate::package::validate::gitignore_covers_delivery;
use crate::repo::{orders as repo_orders, packages};
use crate::services::archive::rebase;
use crate::services::Ctx;
use crate::{secrets, templates, Error, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct Report {
    pub problems: Vec<Problem>,
    /// Not wrong yet, but worth a look (e.g. a live legacy order without
    /// `.gig/JOB.md`).
    pub warnings: Vec<Problem>,
    pub fixed: Vec<String>,
    /// Orders migrated from v1 that are closed and have no directory on disk; expected, not checked.
    pub legacy_closed_without_dir: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Problem {
    pub scope: String,
    pub message: String,
}

fn problem(out: &mut Vec<Problem>, scope: impl Into<String>, message: impl Into<String>) {
    out.push(Problem {
        scope: scope.into(),
        message: message.into(),
    });
}

pub fn run(ctx: &Ctx, fix: bool) -> Result<Report> {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let mut fixed = Vec::new();
    let mut legacy_closed_without_dir = Vec::new();

    for order in repo_orders::list(&ctx.conn, true)? {
        let scope = format!("#{} {}", order.id, order.slug);
        // v1 archived projects were often deleted after archiving; nothing to repair.
        if order.legacy_id.is_some() && !order.status.is_active() {
            let root = order.archive_path.as_deref().or(order.dev_path.as_deref());
            if !root.map(Path::new).is_some_and(Path::is_dir) {
                legacy_closed_without_dir.push(scope);
                continue;
            }
        }
        let root = if order.status == OrderStatus::Archived {
            order.archive_path.as_deref()
        } else {
            order.dev_path.as_deref()
        };
        match root.map(Path::new) {
            Some(p) if p.is_dir() => {
                // Orders migrated from v1 predate the v2 file rules and are not retrofitted,
                // but a live one without JOB.md is easy to miss, so it is a warning.
                if order.status.is_active()
                    && order.legacy_id.is_some()
                    && !p.join(".gig/JOB.md").is_file()
                {
                    problem(
                        &mut warnings,
                        &scope,
                        format!(
                            "{} order has no .gig/JOB.md: a legacy order not adopted into the workflow",
                            order.status
                        ),
                    );
                }
                if order.status.is_active() && order.legacy_id.is_none() {
                    for f in [".gig/JOB.md", ".gig/QUOTE.md"] {
                        if !p.join(f).is_file() {
                            problem(&mut problems, &scope, format!("missing {f}"));
                        }
                    }
                    if p.join("delivery").is_dir() && !gitignore_covers_delivery(p) {
                        problem(&mut problems, &scope, "delivery/ is not gitignored");
                    }
                }
            }
            Some(p) => {
                let candidates = [
                    ctx.config.general.dev_root.join(&order.slug),
                    ctx.config.general.archive_root.join(&order.slug),
                ];
                let found = candidates.iter().find(|c| c.is_dir());
                match (fix, found) {
                    (true, Some(c)) => {
                        let col = if order.status == OrderStatus::Archived {
                            "archive_path"
                        } else {
                            "dev_path"
                        };
                        repo_orders::set_text(
                            &ctx.conn,
                            order.id,
                            col,
                            Some(&c.to_string_lossy()),
                        )?;
                        fixed.push(format!("{scope}: {col} -> {}", c.display()));
                    }
                    _ => problem(
                        &mut problems,
                        &scope,
                        format!(
                            "directory {} is missing{}",
                            p.display(),
                            found
                                .map(|c| format!(" (found {}; run --fix)", c.display()))
                                .unwrap_or_default()
                        ),
                    ),
                }
            }
            None if order.status != OrderStatus::Cancelled && order.legacy_id.is_none() => {
                problem(&mut problems, &scope, "no directory recorded")
            }
            None => {}
        }
        for pkg in packages::list_for_order(&ctx.conn, order.id)? {
            if pkg.status == PackageStatus::Legacy {
                continue;
            }
            let zip = resolve_relative(&pkg.zip_path, root);
            if !zip.is_file() {
                // An archive that predates path rewriting left the row pointing at the old
                // project directory; the files are under the archive path.
                if let Some(new_root) = moved_root(&order, root) {
                    let old_roots = [
                        order.dev_path.as_deref().map(PathBuf::from),
                        Some(ctx.config.general.dev_root.join(&order.slug)),
                    ];
                    let new_of = |old: &str| {
                        old_roots
                            .iter()
                            .flatten()
                            .find_map(|o| rebase(old, o, new_root))
                    };
                    if let Some(new_zip) = new_of(&pkg.zip_path).filter(|z| Path::new(z).is_file())
                    {
                        if fix {
                            let keep = |new: Option<String>, old: &str| {
                                new.unwrap_or_else(|| old.to_string())
                            };
                            packages::set_paths(
                                &ctx.conn,
                                pkg.id,
                                &keep(new_of(&pkg.dir), &pkg.dir),
                                &keep(new_of(&pkg.manifest_path), &pkg.manifest_path),
                                &new_zip,
                            )?;
                            fixed.push(format!(
                                "{scope}: package {} paths -> {}",
                                pkg.package_id,
                                new_root.display()
                            ));
                        } else {
                            problem(
                                &mut problems,
                                &scope,
                                format!(
                                    "package {} zip missing: {} (found {new_zip}; run --fix)",
                                    pkg.package_id,
                                    zip.display()
                                ),
                            );
                        }
                        continue;
                    }
                }
                // Archiving clears candidates that never went out; only the zips the
                // client got must survive it.
                if order.status == OrderStatus::Archived && pkg.status != PackageStatus::Sent {
                    continue;
                }
                problem(
                    &mut problems,
                    &scope,
                    format!("package {} zip missing: {}", pkg.package_id, zip.display()),
                );
            }
        }
    }

    let tdir = &ctx.config.general.templates_dir;
    let missing = templates::missing(tdir);
    if !missing.is_empty() {
        problem(
            &mut problems,
            "templates",
            format!("missing in {}: {}", tdir.display(), missing.join(", ")),
        );
    }
    for (name, p) in [
        ("dev_root", &ctx.config.general.dev_root),
        ("archive_root", &ctx.config.general.archive_root),
    ] {
        if !p.is_dir() {
            problem(
                &mut problems,
                "config",
                format!("{name} {} is not a directory", p.display()),
            );
        }
    }
    let uploader = ctx.config.delivery.uploader.as_str();
    match UploaderName::parse(uploader) {
        Ok(UploaderName::Baidupcs) => check_baidupcs(&ctx.config.delivery, &mut problems),
        Ok(UploaderName::Folder(name)) => match ctx.config.folder_table(&name) {
            Ok(folder) => {
                if let Err(e) = delivery::folder::check_root(&name, folder) {
                    problem(&mut problems, "folder", message(e));
                }
            }
            Err(e) => problem(&mut problems, "config", message(e)),
        },
        Ok(UploaderName::S3(_)) => {}
        // No default uploader: uploads are off, which is allowed.
        Err(_) if uploader.is_empty() => {}
        Err(e) => problem(
            &mut problems,
            "config",
            format!("delivery.uploader: {}", message(e)),
        ),
    }
    for m in secrets::availability(&ctx.config, &ctx.paths) {
        problem(&mut problems, "secrets", m);
    }
    if ctx.paths.legacy_db_file.is_file() {
        problem(
            &mut problems,
            "legacy",
            format!(
                "v1 database still present at {}; delete it once the migration is verified",
                ctx.paths.legacy_db_file.display()
            ),
        );
    }
    Ok(Report {
        problems,
        warnings,
        fixed,
        legacy_closed_without_dir,
    })
}

/// The message of `e` alone: the scope already says what failed, and
/// "upload failed: ..." would misread a doctor check.
fn message(e: Error) -> String {
    match e {
        Error::Upload(m) | Error::Config(m) | Error::Secrets(m) => m,
        other => other.to_string(),
    }
}

/// baidupcs-go owns its login: ask `who` and report, never fix. The STOKEN
/// cannot be checked without reading credentials, so it is not.
fn check_baidupcs(delivery: &Delivery, problems: &mut Vec<Problem>) {
    if let Err(e) = BaidupcsUploader::new(delivery).who() {
        problem(problems, "baidupcs", message(e));
    }
}

/// The directory an archived order lives in now, if it exists.
fn moved_root<'a>(order: &crate::models::Order, root: Option<&'a str>) -> Option<&'a Path> {
    (order.status == OrderStatus::Archived)
        .then_some(root)
        .flatten()
        .map(Path::new)
        .filter(|p| p.is_dir())
}

/// v1 stored some package paths relative to the project directory.
pub fn resolve_relative(path: &str, root: Option<&str>) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        p
    } else {
        root.map(|r| Path::new(r).join(&p)).unwrap_or(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::orders::tests::make;

    #[test]
    fn stale_package_paths_are_reported_and_fixed_for_an_archived_order() {
        use crate::services::archive::tests::order_with_package;
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = order_with_package(&ctx, "st");
        // Archive the way v1 and the old code did: move the directory, leave the rows.
        let dest = root.path().join("archive/st");
        std::fs::create_dir_all(root.path().join("archive")).unwrap();
        std::fs::rename(root.path().join("dev/st"), &dest).unwrap();
        repo_orders::set_text(
            &ctx.conn,
            o.id,
            "archive_path",
            Some(&dest.to_string_lossy()),
        )
        .unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Archived).unwrap();
        let zip_missing = |r: &Report| {
            r.problems
                .iter()
                .filter(|p| p.message.contains("zip missing"))
                .count()
        };
        let r = run(&ctx, false).unwrap();
        assert_eq!(zip_missing(&r), 1, "{:?}", r.problems);
        assert!(r.fixed.is_empty());
        let r = run(&ctx, true).unwrap();
        assert_eq!(zip_missing(&r), 0, "{:?}", r.problems);
        assert_eq!(r.fixed.len(), 1, "{:?}", r.fixed);
        let p = packages::find(&ctx.conn, o.id, "pk1").unwrap().unwrap();
        assert_eq!(p.zip_path, dest.join("delivery/pk1.zip").to_string_lossy());
        assert_eq!(p.dir, dest.join("delivery/pk1").to_string_lossy());
        assert!(run(&ctx, false).unwrap().fixed.is_empty());
    }

    #[test]
    fn an_archived_order_may_lose_unsent_zips_but_not_sent_ones() {
        use crate::services::archive::tests::order_with_package;
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = order_with_package(&ctx, "gone");
        let dest = root.path().join("archive/gone");
        std::fs::create_dir_all(root.path().join("archive")).unwrap();
        std::fs::rename(root.path().join("dev/gone"), &dest).unwrap();
        repo_orders::set_text(
            &ctx.conn,
            o.id,
            "archive_path",
            Some(&dest.to_string_lossy()),
        )
        .unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Archived).unwrap();
        // The archive cleanup removed the candidate zip; the row still points at it.
        std::fs::remove_file(dest.join("delivery/pk1.zip")).unwrap();
        let zip_missing = |r: &Report| {
            r.problems
                .iter()
                .filter(|p| p.message.contains("zip missing"))
                .count()
        };
        assert_eq!(
            zip_missing(&run(&ctx, false).unwrap()),
            0,
            "never sent: expected loss"
        );
        let pkg = packages::find(&ctx.conn, o.id, "pk1").unwrap().unwrap();
        packages::mark_sent(
            &ctx.conn,
            pkg.id,
            &packages::Sent {
                sent_at: "2026-11-23T00:00:00Z",
                channel: crate::models::Channel::Pan,
                uploader: None,
                remote_url: None,
                short_url: None,
                expires_at: None,
            },
        )
        .unwrap();
        assert_eq!(
            zip_missing(&run(&ctx, false).unwrap()),
            1,
            "what the client got must stay"
        );
    }

    #[test]
    fn a_live_legacy_order_without_job_md_is_a_warning() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "old");
        ctx.conn
            .execute("UPDATE orders SET legacy_id = 7 WHERE id = ?1", [o.id])
            .unwrap();
        let dev = PathBuf::from(o.dev_path.unwrap());
        let job_warnings = |r: &Report| {
            r.warnings
                .iter()
                .filter(|w| w.message.contains(".gig/JOB.md"))
                .count()
        };
        std::fs::remove_file(dev.join(".gig/JOB.md")).unwrap();
        let r = run(&ctx, false).unwrap();
        assert_eq!(job_warnings(&r), 1, "{:?}", r.warnings);
        assert!(r.problems.iter().all(|p| !p.message.contains("JOB.md")));
        std::fs::write(dev.join(".gig/JOB.md"), "x").unwrap();
        assert_eq!(job_warnings(&run(&ctx, false).unwrap()), 0);
    }

    #[test]
    fn a_folder_default_needs_its_table_and_a_mounted_path() {
        let root = tempfile::tempdir().unwrap();
        let mut ctx = Ctx::for_test(root.path());
        let share = root.path().join("share");
        ctx.config.delivery.uploader = "folder:vm".into();
        let found = |ctx: &Ctx| -> Vec<(String, String)> {
            run(ctx, false)
                .unwrap()
                .problems
                .into_iter()
                .filter(|p| p.message.contains("folder"))
                .map(|p| (p.scope, p.message))
                .collect()
        };
        let p = found(&ctx);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].1.contains("delivery.folder.vm"), "{p:?}");
        ctx.config.delivery.folder.insert(
            "vm".into(),
            crate::config::Folder {
                path: share.clone(),
            },
        );
        let p = found(&ctx);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].0, "folder");
        std::fs::create_dir(&share).unwrap();
        assert!(found(&ctx).is_empty());
    }
}
