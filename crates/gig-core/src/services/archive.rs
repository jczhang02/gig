//! Archive: preview the dirty state, then move (or purge) the project directory.

use crate::context;
use crate::models::{Order, OrderStatus, PackageStatus};
use crate::repo::{orders as repo_orders, packages, scorecards};
use crate::services::{require_yes, Ctx};
use crate::{clock, Error, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

const LARGE_FILE_BYTES: u64 = 50 * 1024 * 1024;

pub struct ArchiveOptions {
    pub yes: bool,
    pub before_warranty_end: bool,
    pub no_scorecard: bool,
    pub purge: bool,
    /// List every dirty and large file instead of the first [`LIST_LIMIT`].
    pub full: bool,
}

/// Dirty and large files listed in a report unless `full` asks for all;
/// the totals always count everything.
pub const LIST_LIMIT: usize = 10;

#[derive(Debug, Serialize)]
pub struct ArchiveReport {
    pub order: Order,
    pub dry_run: bool,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub purge: bool,
    /// `git status --porcelain` lines, the first [`LIST_LIMIT`] unless `full`.
    pub git_dirty: Vec<String>,
    pub git_dirty_total: usize,
    /// Files of 50 MB and up, largest first, the first [`LIST_LIMIT`] unless `full`.
    pub large_files: Vec<LargeFile>,
    pub large_files_total: usize,
    pub large_files_bytes: u64,
    pub unsent_packages: Vec<String>,
    pub missing_scorecard: bool,
    pub blockers: Vec<String>,
    /// Worth knowing, never a reason to refuse (e.g. the platform payout is open).
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct LargeFile {
    pub path: String,
    pub bytes: u64,
}

pub fn archive(ctx: &Ctx, key: Option<&str>, opts: &ArchiveOptions) -> Result<ArchiveReport> {
    let order = context::resolve_key_or_cwd(&ctx.conn, key)?;
    let today = clock::today();
    let mut blockers = Vec::new();
    match order.status {
        OrderStatus::Paid => {
            if let Some(until) = &order.warranty_until {
                if until.as_str() > today.as_str() && !opts.before_warranty_end {
                    blockers.push(format!(
                        "warranty runs until {until}; pass --before-warranty-end to archive anyway"
                    ));
                }
            }
        }
        OrderStatus::Cancelled => {}
        s => blockers.push(format!("archive needs paid or cancelled, order is {s}")),
    }
    let missing_scorecard =
        scorecards::find(&ctx.conn, order.id)?.is_none() && order.status == OrderStatus::Paid;
    if missing_scorecard && !opts.no_scorecard {
        blockers.push("no scorecard; run gig scorecard first or pass --no-scorecard".into());
    }
    let mut warnings = Vec::new();
    if order.awaiting_payout() {
        warnings.push(
            "platform payout not recorded; archive keeps it in gig ls until gig paid --received"
                .into(),
        );
    }
    let source = order.dev_path.as_deref().map(PathBuf::from);
    let destination = ctx.config.general.archive_root.join(&order.slug);
    let mut git_dirty = Vec::new();
    let mut large_files = Vec::new();
    match &source {
        Some(src) if src.is_dir() => {
            git_dirty = git_status(src);
            walk_large(src, src, &mut large_files)?;
        }
        Some(src) if order.legacy_id.is_some() => git_dirty.push(format!(
            "(legacy order; {} is gone, nothing to move)",
            src.display()
        )),
        Some(src) => blockers.push(format!(
            "project directory {} does not exist",
            src.display()
        )),
        None if order.legacy_id.is_some() => {}
        None => blockers.push("order has no dev_path".into()),
    }
    large_files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let git_dirty_total = git_dirty.len();
    let large_files_total = large_files.len();
    let large_files_bytes = large_files.iter().map(|(_, b)| b).sum();
    if !opts.full {
        git_dirty.truncate(LIST_LIMIT);
        large_files.truncate(LIST_LIMIT);
    }
    if !opts.purge && destination.exists() {
        blockers.push(format!("{} already exists", destination.display()));
    }
    let unsent_packages: Vec<String> = packages::list_for_order(&ctx.conn, order.id)?
        .into_iter()
        .filter(|p| p.status != PackageStatus::Sent)
        .map(|p| p.package_id)
        .collect();

    let report = |order: Order, dry_run: bool| ArchiveReport {
        source: source.as_ref().map(|p| p.to_string_lossy().into_owned()),
        destination: (!opts.purge).then(|| destination.to_string_lossy().into_owned()),
        purge: opts.purge,
        git_dirty: git_dirty.clone(),
        git_dirty_total,
        large_files_total,
        large_files_bytes,
        large_files: large_files
            .iter()
            .map(|(p, b)| LargeFile {
                path: p.clone(),
                bytes: *b,
            })
            .collect(),
        unsent_packages: unsent_packages.clone(),
        missing_scorecard,
        blockers: blockers.clone(),
        warnings: warnings.clone(),
        order,
        dry_run,
    };

    if !opts.yes || !blockers.is_empty() {
        if opts.yes {
            return Err(Error::InvalidState(blockers.join("; ")));
        }
        return Ok(report(order, true));
    }
    require_yes(opts.yes, "archive")?;
    let now = clock::now();
    let src = match &source {
        Some(s) if s.is_dir() => s.clone(),
        _ => {
            // Legacy order without a directory: record the archive only.
            repo_orders::append_note(
                &ctx.conn,
                order.id,
                &now,
                "archived without a directory (legacy)",
            )?;
            repo_orders::set_text(&ctx.conn, order.id, "archived_at", Some(&now))?;
            repo_orders::set_status(&ctx.conn, order.id, OrderStatus::Archived)?;
            let order = repo_orders::find_by_id(&ctx.conn, order.id)?;
            return Ok(report(order, false));
        }
    };
    if opts.purge {
        std::fs::remove_dir_all(&src).map_err(|e| Error::PathUnavailable(src.clone(), e))?;
        repo_orders::append_note(
            &ctx.conn,
            order.id,
            &now,
            "project directory purged at archive",
        )?;
    } else {
        std::fs::create_dir_all(&ctx.config.general.archive_root)
            .map_err(|e| Error::PathUnavailable(ctx.config.general.archive_root.clone(), e))?;
        move_path(&src, &destination)?;
    }
    // One transaction for every row the move invalidates; if it fails, put the directory back.
    let rows = (|| -> Result<()> {
        let tx = ctx.conn.unchecked_transaction()?;
        if !opts.purge {
            repo_orders::set_text(
                &tx,
                order.id,
                "archive_path",
                Some(&destination.to_string_lossy()),
            )?;
            for p in packages::list_for_order(&tx, order.id)? {
                let moved = |old: &str| rebase(old, &src, &destination).unwrap_or(old.to_string());
                packages::set_paths(
                    &tx,
                    p.id,
                    &moved(&p.dir),
                    &moved(&p.manifest_path),
                    &moved(&p.zip_path),
                )?;
            }
        }
        repo_orders::set_text(&tx, order.id, "archived_at", Some(&now))?;
        repo_orders::set_status(&tx, order.id, OrderStatus::Archived)?;
        Ok(tx.commit()?)
    })();
    if let Err(e) = rows {
        if !opts.purge {
            let _ = move_path(&destination, &src);
        }
        return Err(e);
    }
    let order = repo_orders::find_by_id(&ctx.conn, order.id)?;
    Ok(report(order, false))
}

/// `path` with its leading `from` replaced by `to`; `None` if it is not under `from`
/// (a relative v1 path, or a path outside the project).
pub(crate) fn rebase(path: &str, from: &Path, to: &Path) -> Option<String> {
    let rest = Path::new(path).strip_prefix(from).ok()?;
    Some(to.join(rest).to_string_lossy().into_owned())
}

/// Move a file or directory; copy and remove when `src` and `dst` are on different devices.
pub(super) fn move_path(src: &Path, dst: &Path) -> Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV: cross-device; copy then remove.
            if src.is_dir() {
                copy_dir(src, dst)?;
                std::fs::remove_dir_all(src)
            } else {
                std::fs::copy(src, dst)?;
                std::fs::remove_file(src)
            }
            .map_err(|e| Error::PathUnavailable(src.to_path_buf(), e))
        }
        Err(e) => Err(Error::PathUnavailable(dst.to_path_buf(), e)),
    }
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let meta = entry.metadata()?;
        if meta.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if meta.file_type().is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(entry.path())?, &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

// --no-optional-locks: a plain status refreshes .git/index under
// index.lock, which can make an agent's concurrent commit fail.
fn git_status(dir: &Path) -> Vec<String> {
    let out = super::git()
        .args(["--no-optional-locks", "-C", &dir.to_string_lossy()])
        .args(["status", "--porcelain"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.to_string())
            .collect(),
        _ => vec!["(git status unavailable)".into()],
    }
}

fn walk_large(root: &Path, dir: &Path, out: &mut Vec<(String, u64)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if path.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            walk_large(root, &path, out)?;
        } else if meta.len() >= LARGE_FILE_BYTES {
            out.push((
                path.strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned(),
                meta.len(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::services::orders::{self, tests::make, ScorecardInput};
    use std::path::Path;

    fn opts(yes: bool) -> ArchiveOptions {
        ArchiveOptions {
            yes,
            before_warranty_end: false,
            no_scorecard: false,
            purge: false,
            full: false,
        }
    }

    /// An order with a package row as `gig package build` records it: absolute paths
    /// under the project directory. Returns the order, ready to archive.
    pub(crate) fn order_with_package(ctx: &Ctx, slug: &str) -> Order {
        let o = make(ctx, slug);
        orders::start(ctx, Some(slug)).unwrap();
        let dev = PathBuf::from(o.dev_path.as_deref().unwrap());
        let delivery = dev.join("delivery");
        std::fs::create_dir_all(delivery.join("pk1")).unwrap();
        std::fs::write(delivery.join("pk1.zip"), "zip").unwrap();
        std::fs::write(delivery.join("pk1.manifest.toml"), "m").unwrap();
        packages::upsert(
            &ctx.conn,
            &packages::NewPackage {
                order_id: o.id,
                package_id: "pk1",
                kind: crate::models::PackageKind::Full,
                dir: &delivery.join("pk1").to_string_lossy(),
                manifest_path: &delivery.join("pk1.manifest.toml").to_string_lossy(),
                zip_path: &delivery.join("pk1.zip").to_string_lossy(),
                zip_sha256: None,
                file_count: Some(1),
                status: PackageStatus::Checked,
                checked_at: None,
                sent_at: None,
                channel: None,
                uploader: None,
                remote_url: None,
                short_url: None,
                expires_at: None,
                created_at: "2020-01-01T00:00:00Z",
            },
        )
        .unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        orders::paid(
            ctx,
            Some(slug),
            Some("2020-01-01"),
            None,
            None,
            Some("2020-01-02"),
        )
        .unwrap();
        o
    }

    #[test]
    fn archive_rewrites_package_paths_and_doctor_stays_clean() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = order_with_package(&ctx, "pk");
        let mut a = opts(true);
        a.no_scorecard = true;
        archive(&ctx, Some("pk"), &a).unwrap();
        let dest = root.path().join("archive/pk");
        let p = packages::find(&ctx.conn, o.id, "pk1").unwrap().unwrap();
        assert_eq!(p.zip_path, dest.join("delivery/pk1.zip").to_string_lossy());
        assert_eq!(p.dir, dest.join("delivery/pk1").to_string_lossy());
        assert_eq!(
            p.manifest_path,
            dest.join("delivery/pk1.manifest.toml").to_string_lossy()
        );
        assert!(Path::new(&p.zip_path).is_file());
        let r = crate::services::doctor::run(&ctx, false).unwrap();
        assert!(
            r.problems
                .iter()
                .all(|p| !p.message.contains("zip missing")),
            "{:?}",
            r.problems
        );
    }

    #[test]
    fn open_payout_is_a_warning_not_a_blocker() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "pw");
        orders::start(&ctx, Some("pw")).unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        orders::paid(&ctx, Some("pw"), Some("2020-01-01"), None, None, None).unwrap();
        let mut o = opts(false);
        o.no_scorecard = true;
        let r = archive(&ctx, Some("pw"), &o).unwrap();
        assert!(r.blockers.is_empty(), "{:?}", r.blockers);
        assert_eq!(r.warnings.len(), 1);
        orders::paid(&ctx, Some("pw"), None, None, None, Some("2020-02-01")).unwrap();
        assert!(archive(&ctx, Some("pw"), &o).unwrap().warnings.is_empty());
    }

    #[test]
    fn archive_moves_after_warranty_and_scorecard() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "ar");
        orders::start(&ctx, Some("ar")).unwrap();
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        orders::paid(&ctx, Some("ar"), Some("2020-01-01"), None, None, None).unwrap();

        let r = archive(&ctx, Some("ar"), &opts(false)).unwrap();
        assert!(r.dry_run);
        assert!(r.blockers.iter().any(|b| b.contains("scorecard")));
        assert_eq!(
            archive(&ctx, Some("ar"), &opts(true)).unwrap_err().code(),
            "invalid_state"
        );

        orders::scorecard(
            &ctx,
            Some("ar"),
            &ScorecardInput {
                decisions: 1,
                repeat_questions: 0,
                cleanups: 0,
                report_reworks: 0,
                score: 5,
                note: None,
            },
        )
        .unwrap();
        let r = archive(&ctx, Some("ar"), &opts(true)).unwrap();
        assert!(!r.dry_run);
        assert_eq!(r.order.status, OrderStatus::Archived);
        let dest = root.path().join("archive/ar");
        assert!(dest.join(".gig/JOB.md").is_file());
        assert!(!root.path().join("dev/ar").exists());
        assert_eq!(
            orders::cd(&ctx, Some("ar")).unwrap(),
            dest.to_string_lossy()
        );
    }

    #[test]
    fn warranty_blocks_until_flag() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = make(&ctx, "wb");
        repo_orders::set_status(&ctx.conn, o.id, OrderStatus::Delivered).unwrap();
        orders::paid(&ctx, Some("wb"), None, None, None, None).unwrap();
        let r = archive(
            &ctx,
            Some("wb"),
            &ArchiveOptions {
                yes: false,
                before_warranty_end: false,
                no_scorecard: true,
                purge: false,
                full: false,
            },
        )
        .unwrap();
        assert!(r.blockers.iter().any(|b| b.contains("warranty")));
        let r = archive(
            &ctx,
            Some("wb"),
            &ArchiveOptions {
                yes: true,
                before_warranty_end: true,
                no_scorecard: true,
                purge: true,
                full: false,
            },
        )
        .unwrap();
        assert!(r.purge);
        assert!(!root.path().join("dev/wb").exists());
        assert!(r.order.archive_path.is_none());
    }

    #[test]
    fn a_dry_run_lists_the_ten_largest_and_counts_the_rest() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        let o = order_with_package(&ctx, "big");
        let dev = PathBuf::from(o.dev_path.as_deref().unwrap());
        for i in 0..12u64 {
            // Sparse: sizes above the 50 MB line without writing them.
            let f = std::fs::File::create(dev.join(format!("big{i:02}.bin"))).unwrap();
            f.set_len(LARGE_FILE_BYTES + i * 1024).unwrap();
        }
        let r = archive(
            &ctx,
            Some("big"),
            &ArchiveOptions {
                no_scorecard: true,
                ..opts(false)
            },
        )
        .unwrap();
        assert_eq!(r.large_files.len(), LIST_LIMIT);
        assert_eq!(r.large_files_total, 12);
        assert_eq!(r.large_files[0].path, "big11.bin", "largest first");
        assert!(r.git_dirty.len() <= LIST_LIMIT);
        assert!(r.git_dirty_total >= 12, "{}", r.git_dirty_total);
        let r = archive(
            &ctx,
            Some("big"),
            &ArchiveOptions {
                no_scorecard: true,
                full: true,
                ..opts(false)
            },
        )
        .unwrap();
        assert_eq!(r.large_files.len(), 12);
        assert_eq!(r.git_dirty.len(), r.git_dirty_total);
    }

    #[test]
    fn cancelled_orders_can_be_archived() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Ctx::for_test(root.path());
        make(&ctx, "cx");
        orders::cancel(&ctx, Some("cx"), "gone", true).unwrap();
        let r = archive(
            &ctx,
            Some("cx"),
            &ArchiveOptions {
                yes: true,
                before_warranty_end: false,
                no_scorecard: false,
                purge: false,
                full: false,
            },
        )
        .unwrap();
        assert_eq!(r.order.status, OrderStatus::Archived);
    }

    #[test]
    fn the_dirty_file_check_never_writes_the_git_index() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let ok = crate::services::git()
                .args(["-C", &dir.path().to_string_lossy()])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        run(&["init", "-q"]);
        std::fs::write(dir.path().join("f"), "one").unwrap();
        run(&["add", "f"]);
        // A newer mtime on an indexed file makes a plain status refresh the
        // index, which takes index.lock.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.path().join("f"), "one").unwrap();
        let index = dir.path().join(".git/index");
        let before = std::fs::metadata(&index).unwrap().modified().unwrap();
        assert_eq!(git_status(dir.path()), ["A  f"]);
        let after = std::fs::metadata(&index).unwrap().modified().unwrap();
        assert_eq!(before, after);
    }
}
