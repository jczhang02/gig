// TUI-SPEC section 6: the upload runs on a worker thread with its own
// `Ctx`, which sends its progress and its result back over a channel while
// the dashboard keeps taking keys. The service functions build their own
// `UploadOpts`, so the progress callback rides in on gig-core's decorating
// `WithProgress` uploader.

use crate::data::OrderRow;
use crate::dock::ResultLine;
use gig_core::config::{Config, Delivery, Paths};
use gig_core::delivery::{is_folder_uploader, uploader_choices, Progress, Uploader, WithProgress};
use gig_core::models::{OrderStatus, Package, PackageKind, PackageStatus};
use gig_core::services::{artifacts, packages, Ctx};
use gig_core::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadKind {
    Package { slug: String, package_id: String },
    Artifact { slug: String, path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadJob {
    pub kind: UploadKind,
    // A name: the app builds the uploader on the UI thread, so a `config` or
    // `secrets` refusal shows at once (TUI-SPEC section 6).
    pub uploader: String,
}

// The configured default first, so option 1 is what the config asks for;
// then the rest of what gig-core offers, once each.
pub fn uploader_options(delivery: &Delivery) -> Vec<String> {
    let default = delivery.uploader.trim();
    let first = (!default.is_empty()).then(|| default.to_string());
    let rest = uploader_choices(delivery)
        .into_iter()
        .map(|c| c.to_string())
        .filter(|c| c != default);
    first.into_iter().chain(rest).collect()
}

impl UploadJob {
    pub fn new(kind: UploadKind, uploader: &str) -> Self {
        Self {
            kind,
            uploader: uploader.to_string(),
        }
    }

    pub fn slug(&self) -> &str {
        match &self.kind {
            UploadKind::Package { slug, .. } | UploadKind::Artifact { slug, .. } => slug,
        }
    }

    pub fn what(&self) -> String {
        match &self.kind {
            UploadKind::Package { package_id, .. } => package_id.clone(),
            UploadKind::Artifact { path, .. } => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
        }
    }

    pub fn folder_copy(&self) -> bool {
        is_folder_uploader(&self.uploader)
    }

    // A Folder Copy says so, as its dialog option does.
    pub fn label(&self) -> String {
        if self.folder_copy() {
            return format!("Copying {} into {}", self.what(), self.uploader);
        }
        format!("Uploading {}", self.what())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub what: String,
    // `None` for artifacts, which never change the order's status.
    pub order_status: Option<OrderStatus>,
    // The Short Link over the URL, since the client gets the stable one;
    // a Folder Copy has no link at all (CONTEXT.md), only its path.
    pub link: Option<String>,
    // The link already carries it as `?pwd=`.
    pub pwd: Option<String>,
    pub copied_to: Option<String>,
    // gig-core kept a send recorded while the upload ran (TUI-SPEC 6).
    pub not_recorded: Option<String>,
    // gig-core's word on the order an artifact left as it was (no full
    // package has delivered it); it stands where a package's status does.
    pub warnings: Vec<String>,
}

impl Uploaded {
    fn new(
        what: String,
        order_status: Option<OrderStatus>,
        folder: bool,
        url: Option<String>,
        short_url: Option<String>,
        pwd: Option<String>,
    ) -> Self {
        let (link, copied_to) = if folder {
            (None, url)
        } else {
            (short_url.or(url), None)
        };
        Self {
            what,
            order_status,
            link,
            pwd,
            copied_to,
            not_recorded: None,
            warnings: Vec::new(),
        }
    }
}

// The parts come in the order a short row keeps them: what went out,
// where the link went, a Pan Share's code, the order's new status (for an
// artifact, gig-core's warning that the order stays as it was); the link
// follows, drawn as a link. `copied` is `None` when there was no link to
// copy (a Folder Copy, whose place in the share comes last instead).
pub fn result_line(
    job: &UploadJob,
    done: &Uploaded,
    copied: Option<std::io::Result<crate::clipboard::Copied>>,
) -> ResultLine {
    let mut parts = vec![match &done.copied_to {
        Some(_) => format!("copied {} into {}", done.what, job.uploader),
        None => format!("uploaded {}", done.what),
    }];
    // The reason is left out so the link keeps its room on the row.
    let not_copied = matches!(copied, Some(Err(_)));
    match copied {
        Some(Ok(how)) => parts.push(how.words().into()),
        Some(Err(_)) => parts.push("not copied".into()),
        None => {}
    }
    if let Some(pwd) = &done.pwd {
        parts.push(format!("code {pwd}"));
    }
    if let Some(s) = done.order_status {
        parts.push(format!("order {}", crate::views::status_word(s)));
    }
    parts.extend(done.warnings.iter().cloned());
    if done.link.is_none() && done.copied_to.is_none() {
        parts.push("no link returned".into());
    }
    if let Some(path) = &done.copied_to {
        parts.push(in_share(path));
    }
    if let Some(why) = &done.not_recorded {
        parts = vec![why.clone()];
    }
    let text = parts.join(" \u{b7} ");
    let line = if not_copied || done.not_recorded.is_some() || !done.warnings.is_empty() {
        ResultLine::warning(text)
    } else {
        ResultLine::done(text)
    };
    match &done.link {
        Some(link) => line.with_link(link.clone()),
        None => line,
    }
}

// A Folder Copy lands at `<share>/<order slug>/<file>` (CONTEXT.md), and
// the line already names the share: the last two parts say the rest, and
// a cut line keeps the file name.
fn in_share(path: &str) -> String {
    let parts: Vec<&str> = Path::new(path)
        .components()
        .rev()
        .take(2)
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    match parts.as_slice() {
        [file, dir] if *dir != "/" => format!("{dir}/{file}"),
        _ => path.to_string(),
    }
}

pub fn refuse_second(running: &Running) -> ResultLine {
    ResultLine::refused(format!(
        "one upload at a time: {} has not finished",
        running.job.what()
    ))
}

// A refusal when `slug` is the order whose upload is running.
pub fn busy_with(running: Option<&Running>, slug: Option<&str>) -> Option<ResultLine> {
    let running = running?;
    (Some(running.job.slug()) == slug).then(|| {
        ResultLine::refused(format!(
            "{} is uploading; wait for it to finish",
            running.job.what()
        ))
    })
}

pub fn checked_packages(row: &OrderRow) -> Vec<&Package> {
    row.packages
        .iter()
        .filter(|p| p.status == PackageStatus::Checked)
        .collect()
}

// Mirrors gig-core's `after_send`, so the dialog can say what the order
// becomes before anything is sent: a preview changes nothing; a full
// package delivers an order in progress (or re-delivers a delivered one)
// and keeps a paid one paid (a warranty revision).
pub fn state_after(status: OrderStatus, kind: PackageKind) -> OrderStatus {
    match (kind, status) {
        (PackageKind::Full, OrderStatus::InProgress | OrderStatus::Delivered) => {
            OrderStatus::Delivered
        }
        _ => status,
    }
}

// The binary unit `bytes` reads in: its divisor and name; `None` under
// 1 KB, which is printed in whole bytes.
fn size_unit(bytes: u64) -> Option<(f64, &'static str)> {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return None;
    }
    let mut scale = 1024.0;
    let mut unit = 0;
    while bytes as f64 / scale >= 1024.0 && unit < UNITS.len() - 1 {
        scale *= 1024.0;
        unit += 1;
    }
    Some((scale, UNITS[unit]))
}

pub fn human_size(bytes: u64) -> String {
    match size_unit(bytes) {
        None => format!("{bytes} B"),
        Some((scale, unit)) => format!("{:.1} {unit}", bytes as f64 / scale),
    }
}

// Both numbers in the total's unit, so they read as a fraction:
// `34.2 / 80.0 MB`.
pub fn bytes_of(sent: u64, total: u64) -> String {
    match size_unit(total) {
        None => format!("{} / {total} B", sent.min(total)),
        Some((scale, unit)) => {
            let (s, t) = (sent.min(total) as f64 / scale, total as f64 / scale);
            format!("{s:.1} / {t:.1} {unit}")
        }
    }
}

pub fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

pub fn expand_home(typed: &str) -> PathBuf {
    let typed = typed.trim();
    match std::env::var_os("HOME") {
        Some(home) if typed == "~" => PathBuf::from(home),
        Some(home) => match typed.strip_prefix("~/") {
            Some(rest) => Path::new(&home).join(rest),
            None => PathBuf::from(typed),
        },
        None => PathBuf::from(typed),
    }
}

// `total` 0 means the uploader has not reported yet: a single S3 PUT
// reports only at the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub job: UploadJob,
    pub since: Instant,
    pub sent: u64,
    pub total: u64,
}

impl Running {
    pub fn new(job: UploadJob, since: Instant) -> Self {
        Self {
            job,
            since,
            sent: 0,
            total: 0,
        }
    }

    pub fn stats(&self, now: Instant) -> String {
        let took = elapsed(now.saturating_duration_since(self.since));
        if self.total == 0 {
            return took;
        }
        format!("{took} \u{b7} {}", bytes_of(self.sent, self.total))
    }
}

#[derive(Debug)]
pub enum Msg {
    Progress { sent: u64, total: u64 },
    Done(Result<Uploaded>),
}

// Dropping it detaches the thread: quitting during an upload ends the
// process, and the upload with it.
pub struct Worker {
    pub job: UploadJob,
    rx: Receiver<Msg>,
    _thread: JoinHandle<()>,
}

// The worker opens its own connection: a connection may move between
// threads but not be shared, and the UI thread keeps reading and writing
// through its own meanwhile.
pub fn spawn(
    paths: Paths,
    config: Config,
    job: UploadJob,
    uploader: Box<dyn Uploader>,
) -> Result<Worker> {
    let (tx, rx) = mpsc::channel();
    // A message left by an earlier worker must not be reported for this one.
    let _ = crate::terminal::take_worker_panic();
    let kept = job.clone();
    let thread = thread::Builder::new()
        .name(crate::terminal::WORKER_THREAD.into())
        .spawn(move || {
            let sink = tx.clone();
            let progress: Progress = Arc::new(move |sent, total| {
                let _ = sink.send(Msg::Progress { sent, total });
            });
            let run = std::panic::AssertUnwindSafe(|| {
                let ctx = Ctx {
                    conn: gig_core::db::open(&paths.db_file)?,
                    paths,
                    config,
                };
                run_job(&ctx, &job, uploader.as_ref(), progress)
            });
            let result = std::panic::catch_unwind(run).unwrap_or_else(|payload| {
                let what = crate::terminal::take_worker_panic()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                Err(Error::Upload(format!("upload worker panicked: {what}")))
            });
            let _ = tx.send(Msg::Done(result));
        })
        .map_err(|e| Error::Upload(format!("cannot start the upload worker: {e}")))?;
    Ok(Worker {
        job: kept,
        rx,
        _thread: thread,
    })
}

fn gone() -> Msg {
    Msg::Done(Err(Error::Upload(
        "the upload worker stopped without a result".into(),
    )))
}

impl Worker {
    pub fn drain(&self) -> Vec<Msg> {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(m) => out.push(m),
                Err(TryRecvError::Empty) => return out,
                Err(TryRecvError::Disconnected) => {
                    if !out.iter().any(|m| matches!(m, Msg::Done(_))) {
                        out.push(gone());
                    }
                    return out;
                }
            }
        }
    }
}

// The same service call as the CLI, so both record a send the same way.
fn run_job(
    ctx: &Ctx,
    job: &UploadJob,
    uploader: &dyn Uploader,
    progress: Progress,
) -> Result<Uploaded> {
    let folder = is_folder_uploader(uploader.name());
    let wrapped = WithProgress::new(uploader, progress);
    let uploader: &dyn Uploader = &wrapped;
    match &job.kind {
        UploadKind::Package { slug, package_id } => {
            let r = packages::upload(ctx, Some(slug), package_id, true, uploader)?;
            Ok(Uploaded {
                not_recorded: r.not_recorded,
                ..Uploaded::new(
                    package_id.clone(),
                    Some(r.order_status),
                    folder,
                    r.url,
                    r.short_url,
                    r.pwd,
                )
            })
        }
        UploadKind::Artifact { slug, path } => {
            let r = artifacts::upload(ctx, Some(slug), path, true, uploader)?;
            Ok(Uploaded {
                warnings: r.warnings,
                ..Uploaded::new(job.what(), None, folder, r.url, r.short_url, r.pwd)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::Copied;
    use crate::dock::ResultKind;

    #[test]
    fn resulting_states() {
        use OrderStatus::*;
        assert_eq!(state_after(InProgress, PackageKind::Full), Delivered);
        assert_eq!(state_after(Delivered, PackageKind::Full), Delivered);
        assert_eq!(state_after(Paid, PackageKind::Full), Paid);
        assert_eq!(state_after(InProgress, PackageKind::Preview), InProgress);
        assert_eq!(state_after(Paid, PackageKind::Preview), Paid);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(120 * 1024 * 1024), "120.0 MB");
    }

    #[test]
    fn progress_reads_as_a_fraction_in_the_totals_unit() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(bytes_of(34 * MB + MB / 5, 80 * MB), "34.2 / 80.0 MB");
        assert_eq!(bytes_of(512 * 1024, 3 * MB), "0.5 / 3.0 MB");
        assert_eq!(bytes_of(300, 900), "300 / 900 B");
        assert_eq!(bytes_of(2048, 4096), "2.0 / 4.0 KB");
        assert_eq!(bytes_of(5 * 1024 * MB, 12 * 1024 * MB), "5.0 / 12.0 GB");
        // A report past the total never reads as more than all of it.
        assert_eq!(bytes_of(901, 900), "900 / 900 B");
    }

    #[test]
    fn elapsed_time() {
        let s = Duration::from_secs;
        assert_eq!(elapsed(s(0)), "0s");
        assert_eq!(elapsed(s(12)), "12s");
        assert_eq!(elapsed(s(187)), "3m 07s");
        assert_eq!(elapsed(s(3720)), "1h 02m");
    }

    fn package(uploader: &str) -> UploadJob {
        UploadJob::new(
            UploadKind::Package {
                slug: "soil".into(),
                package_id: "soil-v1".into(),
            },
            uploader,
        )
    }

    #[test]
    fn labels_name_the_package_or_file_and_a_folder_copy() {
        assert_eq!(package("s3:r2").label(), "Uploading soil-v1");
        assert_eq!(package("baidupcs").label(), "Uploading soil-v1");
        assert_eq!(
            package("folder:vm").label(),
            "Copying soil-v1 into folder:vm"
        );
        let art = UploadJob::new(
            UploadKind::Artifact {
                slug: "soil".into(),
                path: "/tmp/x/report.pdf".into(),
            },
            "s3:a",
        );
        assert_eq!(art.label(), "Uploading report.pdf");
        assert_eq!(art.slug(), "soil");
        assert!(package("folder:vm").folder_copy() && !art.folder_copy());
    }

    #[test]
    fn the_spinner_stats_wait_for_the_first_report() {
        let t0 = Instant::now();
        let mut r = Running::new(package("s3:r2"), t0);
        let now = t0 + Duration::from_secs(12);
        assert_eq!(r.stats(now), "12s");
        r.sent = 512;
        r.total = 1024;
        assert_eq!(r.stats(now), "12s \u{b7} 0.5 / 1.0 KB");
    }

    fn uploaded(link: Option<&str>, pwd: Option<&str>, copy: Option<&str>) -> Uploaded {
        Uploaded {
            what: "soil-v1".into(),
            order_status: Some(OrderStatus::Delivered),
            link: link.map(Into::into),
            pwd: pwd.map(Into::into),
            copied_to: copy.map(Into::into),
            not_recorded: None,
            warnings: vec![],
        }
    }

    fn artifact(link: Option<&str>, pwd: Option<&str>, copy: Option<&str>) -> Uploaded {
        Uploaded {
            what: "demo.mp4".into(),
            order_status: None,
            warnings: vec![
                "order stays in_progress: a delivery artifact does not deliver it".into(),
            ],
            ..uploaded(link, pwd, copy)
        }
    }

    // An artifact names no status; gig-core's warning about the order it
    // left as it was takes that place, before a Folder Copy's path.
    #[test]
    fn an_undelivered_order_turns_an_artifacts_line_amber() {
        let warn = "order stays in_progress: a delivery artifact does not deliver it";
        let link = "https://pan.baidu.com/s/1abc?pwd=x7k2";
        let done = artifact(Some(link), Some("x7k2"), None);
        let r = result_line(&package("baidupcs"), &done, Some(Ok(Copied::Clipboard)));
        assert_eq!(r.kind, ResultKind::Warning);
        assert_eq!(
            r.text,
            format!("uploaded demo.mp4 \u{b7} copied \u{b7} code x7k2 \u{b7} {warn}")
        );
        assert_eq!(r.link.as_deref(), Some(link));
        let done = artifact(None, None, Some("/mnt/vm/soil/demo.mp4"));
        let r = result_line(&package("folder:vm"), &done, None);
        assert_eq!(r.kind, ResultKind::Warning);
        assert_eq!(
            r.text,
            format!("copied demo.mp4 into folder:vm \u{b7} {warn} \u{b7} soil/demo.mp4")
        );
    }

    #[test]
    fn a_short_link_is_copied_and_shown_as_a_link() {
        let done = uploaded(Some("https://go.test/abc"), None, None);
        let r = result_line(&package("s3:r2"), &done, Some(Ok(Copied::Clipboard)));
        assert_eq!(r.kind, ResultKind::Done);
        assert_eq!(
            r.text,
            "uploaded soil-v1 \u{b7} copied \u{b7} order delivered"
        );
        assert_eq!(r.link.as_deref(), Some("https://go.test/abc"));
        let r = result_line(&package("s3:r2"), &done, Some(Ok(Copied::Osc52)));
        assert_eq!(
            r.text,
            "uploaded soil-v1 \u{b7} copied via OSC 52 \u{b7} order delivered"
        );
    }

    #[test]
    fn a_pan_share_names_its_code() {
        let link = "https://pan.baidu.com/s/1abc?pwd=x7k2";
        let done = uploaded(Some(link), Some("x7k2"), None);
        let r = result_line(&package("baidupcs"), &done, Some(Ok(Copied::Clipboard)));
        assert_eq!(
            r.text,
            "uploaded soil-v1 \u{b7} copied \u{b7} code x7k2 \u{b7} order delivered"
        );
        assert_eq!(r.link.as_deref(), Some(link));
    }

    #[test]
    fn a_link_not_copied_is_an_amber_line_that_still_shows_it() {
        let done = uploaded(Some("https://go.test/abc"), None, None);
        let failed = Err(std::io::Error::other("closed"));
        let r = result_line(&package("s3:r2"), &done, Some(failed));
        assert_eq!(r.kind, ResultKind::Warning);
        assert_eq!(
            r.text,
            "uploaded soil-v1 \u{b7} not copied \u{b7} order delivered"
        );
        assert_eq!(r.link.as_deref(), Some("https://go.test/abc"));
    }

    #[test]
    fn a_folder_copy_shows_its_path_and_copies_nothing() {
        let done = uploaded(None, None, Some("/mnt/vm/soil/soil-v1.zip"));
        let r = result_line(&package("folder:vm"), &done, None);
        assert_eq!(r.kind, ResultKind::Done);
        assert_eq!(
            r.text,
            "copied soil-v1 into folder:vm \u{b7} order delivered \u{b7} soil/soil-v1.zip"
        );
        assert_eq!(r.link, None);
        // An artifact leaves the order as it was, so no status is named.
        let mut art = done.clone();
        art.order_status = None;
        let r = result_line(&package("folder:vm"), &art, None);
        assert!(!r.text.contains("order"), "{}", r.text);
        // A path without a directory of its own is shown whole.
        assert_eq!(in_share("/a.zip"), "/a.zip");
        assert_eq!(in_share("a.zip"), "a.zip");
        // An uploader that returned nothing at all says so.
        let none = uploaded(None, None, None);
        let r = result_line(&package("s3:r2"), &none, None);
        assert!(r.text.ends_with("no link returned"), "{}", r.text);
    }

    #[test]
    fn a_folder_upload_keeps_its_path_out_of_the_link() {
        let up = |folder| {
            Uploaded::new(
                "a".into(),
                None,
                folder,
                Some("/mnt/vm/a/a.zip".into()),
                None,
                None,
            )
        };
        assert_eq!(up(true).link, None);
        assert_eq!(up(true).copied_to.as_deref(), Some("/mnt/vm/a/a.zip"));
        assert_eq!(up(false).link.as_deref(), Some("/mnt/vm/a/a.zip"));
        let short = Uploaded::new(
            "a".into(),
            None,
            false,
            Some("https://s3.test/a".into()),
            Some("https://go.test/a".into()),
            None,
        );
        assert_eq!(short.link.as_deref(), Some("https://go.test/a"));
    }

    #[test]
    fn a_second_upload_is_refused_in_red() {
        let r = refuse_second(&Running::new(package("s3:r2"), Instant::now()));
        assert_eq!(r.kind, ResultKind::Refused);
        assert_eq!(r.text, "one upload at a time: soil-v1 has not finished");
    }

    #[test]
    fn the_default_uploader_comes_first_then_the_others_once() {
        use gig_core::config::{Folder, S3};
        let mut d = Delivery::default();
        // A configured binary is offered whether or not it resolves, so
        // the order does not depend on this machine's PATH.
        d.baidupcs.bin = "/nonexistent/baidupcs-go".into();
        for name in ["a", "b"] {
            d.s3.insert(name.into(), S3::default());
        }
        d.folder.insert("vm".into(), Folder::default());
        assert_eq!(
            uploader_options(&d),
            ["baidupcs", "s3:a", "s3:b", "folder:vm"]
        );
        d.uploader = "s3:b".into();
        assert_eq!(
            uploader_options(&d),
            ["s3:b", "baidupcs", "s3:a", "folder:vm"]
        );
        // A default that names nothing configured is still offered first;
        // building it refuses with gig-core's message.
        d.uploader = "s3:gone".into();
        assert_eq!(uploader_options(&d)[0], "s3:gone");
        assert_eq!(uploader_options(&d).len(), 5);
    }
}
