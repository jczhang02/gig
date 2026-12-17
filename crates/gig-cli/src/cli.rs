//! Command-line surface. Every command prints one JSON document, or a human
//! view on a terminal; see docs/v2/SPEC.md section 5.

use clap::{Args, Parser, Subcommand, ValueEnum};

const ABOUT: &str = "Store for freelance orders. Prints a readable view on a terminal, one JSON document otherwise (--json forces JSON).";

#[derive(Parser, Debug)]
#[command(
    name = "gig",
    version,
    about = ABOUT,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Dashboard flags for bare `gig`.
    #[command(flatten)]
    pub tui: TuiArgs,
    /// Print the JSON document even on a terminal (after the command:
    /// `gig ls --json`)
    #[arg(long, global = true)]
    pub json: bool,
}

/// The command surface before bare `gig` opened the dashboard: a subcommand
/// is required and there are no top-level flags. Bare `gig` without a
/// terminal parses with this so agents see exactly the old error.
#[derive(Parser, Debug)]
#[command(name = "gig", version, about = ABOUT)]
pub struct CommandRequired {
    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    pub fn command_name(&self) -> String {
        let Some(command) = &self.command else {
            return "tui".into();
        };
        match command {
            Command::Draft(d) => format!("draft {}", d.name()),
            Command::New(_) => "new".into(),
            Command::Ls(_) => "ls".into(),
            Command::Show(_) => "show".into(),
            Command::Start(_) => "start".into(),
            Command::Change(_) => "change".into(),
            Command::Price(_) => "price".into(),
            Command::Note(_) => "note".into(),
            Command::Paid(_) => "paid".into(),
            Command::Scorecard(_) => "scorecard".into(),
            Command::Archive(_) => "archive".into(),
            Command::Cancel(_) => "cancel".into(),
            Command::Cd(_) => "cd".into(),
            Command::Delete(_) => "delete".into(),
            Command::Package(p) => format!("package {}", p.name()),
            Command::Artifact(a) => format!("artifact {}", a.name()),
            Command::Migrate(_) => "migrate".into(),
            Command::Doctor(_) => "doctor".into(),
            Command::Config(c) => format!("config {}", c.name()),
            Command::Backup => "backup".into(),
            Command::Completion(_) => "completion".into(),
            Command::Tui(_) => "tui".into(),
            Command::Version => "version".into(),
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Pre-order drafts: notes in a hidden directory
    #[command(subcommand)]
    Draft(DraftCmd),
    /// Register an order and scaffold its project directory
    New(NewArgs),
    /// List orders with their next action
    Ls(LsArgs),
    /// Everything about one order
    Show(KeyArg),
    /// queued -> in_progress (or delivered -> in_progress for a revision)
    Start(KeyArg),
    /// Record a requirement change
    Change(ChangeArgs),
    /// Set the price with a reason
    Price(PriceArgs),
    /// Append a timestamped note
    Note(NoteArgs),
    /// The client confirmed the settlement (delivered -> paid; starts the warranty), or the platform payout arrived (--received)
    Paid(PaidArgs),
    /// Record the per-order scorecard
    Scorecard(ScorecardArgs),
    /// Move the project to the archive root (dry run without --yes)
    Archive(ArchiveArgs),
    /// queued | in_progress -> cancelled
    Cancel(CancelArgs),
    /// Print the order's directory
    Cd(KeyArg),
    /// Delete an order row (files untouched)
    Delete(DeleteArgs),
    /// Client packages: build, check, upload, sent, ls
    #[command(subcommand)]
    Package(PackageCmd),
    /// Single files shared outside a package
    #[command(subcommand)]
    Artifact(ArtifactCmd),
    /// Convert a v1 database into the v2 database
    Migrate(MigrateArgs),
    /// Consistency checks
    Doctor(DoctorArgs),
    /// Read or change config.toml
    #[command(subcommand)]
    Config(ConfigCmd),
    /// Copy the database into the backups directory
    Backup,
    /// Print a shell completion script
    Completion(CompletionArgs),
    /// Terminal dashboard for humans (not JSON); same as bare `gig`
    Tui(TuiArgs),
    /// Print the version
    Version,
}

#[derive(Args, Debug, Clone)]
pub struct KeyArg {
    /// Order slug or #id; resolved from the working directory when omitted
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
}

impl KeyArg {
    pub fn get(&self) -> Option<&str> {
        self.order.as_deref().or(self.key.as_deref())
    }
}

#[derive(Subcommand, Debug)]
pub enum DraftCmd {
    /// Create a draft and its NOTES.md
    New(DraftNewArgs),
    /// List open drafts
    Ls(DraftLsArgs),
    /// Snapshot the notes into the database and delete the directory
    Drop(DraftDropArgs),
}

impl DraftCmd {
    fn name(&self) -> &'static str {
        match self {
            DraftCmd::New(_) => "new",
            DraftCmd::Ls(_) => "ls",
            DraftCmd::Drop(_) => "drop",
        }
    }
}

#[derive(Args, Debug)]
pub struct DraftNewArgs {
    pub slug: String,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub material: Option<String>,
    #[arg(long = "type", value_enum)]
    pub project_type: Option<ProjectTypeArg>,
}

#[derive(Args, Debug)]
pub struct DraftLsArgs {
    #[arg(long)]
    pub all: bool,
}

#[derive(Args, Debug)]
pub struct DraftDropArgs {
    pub slug: String,
    #[arg(long)]
    pub reason: String,
    #[arg(long)]
    pub yes: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy)]
#[clap(rename_all = "snake_case")]
pub enum ProjectTypeArg {
    Tool,
    CvMl,
    DataProcessing,
    ResearchWriting,
    Custom,
}

impl ProjectTypeArg {
    pub fn to_model(self) -> gig_core::models::ProjectType {
        use gig_core::models::ProjectType as P;
        match self {
            ProjectTypeArg::Tool => P::Tool,
            ProjectTypeArg::CvMl => P::CvMl,
            ProjectTypeArg::DataProcessing => P::DataProcessing,
            ProjectTypeArg::ResearchWriting => P::ResearchWriting,
            ProjectTypeArg::Custom => P::Custom,
        }
    }
}

#[derive(ValueEnum, Debug, Clone, Copy)]
#[clap(rename_all = "snake_case")]
pub enum StatusArg {
    Queued,
    InProgress,
    Delivered,
    Paid,
}

impl StatusArg {
    pub fn to_model(self) -> gig_core::models::OrderStatus {
        use gig_core::models::OrderStatus as S;
        match self {
            StatusArg::Queued => S::Queued,
            StatusArg::InProgress => S::InProgress,
            StatusArg::Delivered => S::Delivered,
            StatusArg::Paid => S::Paid,
        }
    }
}

#[derive(Args, Debug)]
pub struct NewArgs {
    pub slug: String,
    #[arg(long)]
    pub title: String,
    /// Major units, up to two decimals (800 or 800.50)
    #[arg(long)]
    pub price: Option<String>,
    #[arg(long)]
    pub currency: Option<String>,
    #[arg(long)]
    pub cut_ratio: Option<f64>,
    #[arg(long = "type", value_enum, default_value = "custom")]
    pub project_type: ProjectTypeArg,
    /// Original materials (usually /mnt/virtiofs/<id>/); read-only
    #[arg(long)]
    pub material: Option<String>,
    #[arg(long)]
    pub platform: Option<String>,
    #[arg(long)]
    pub external_id: Option<String>,
    /// Verbatim acceptance message; @FILE reads a file, - reads stdin
    #[arg(long)]
    pub client_words: Option<String>,
    /// Promote the draft with the same slug (its notes go into JOB.md)
    #[arg(long)]
    pub from_draft: bool,
    /// Register an existing directory as is
    #[arg(long)]
    pub adopt: bool,
    /// Initial status for an adopted order
    #[arg(long, value_enum, requires = "adopt")]
    pub status: Option<StatusArg>,
    /// Register only; create no files
    #[arg(long)]
    pub no_scaffold: bool,
}

#[derive(Args, Debug)]
pub struct LsArgs {
    /// Include archived and cancelled orders
    #[arg(short, long)]
    pub all: bool,
}

#[derive(Args, Debug)]
pub struct ChangeArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    #[arg(long)]
    pub desc: String,
    /// Major units; may be negative
    #[arg(long, default_value = "0")]
    pub price_delta: String,
}

#[derive(Args, Debug)]
pub struct PriceArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    #[arg(long)]
    pub amount: String,
    #[arg(long)]
    pub reason: String,
}

#[derive(Args, Debug)]
pub struct NoteArgs {
    /// Order slug or #id; resolved from the working directory when omitted
    #[arg(long)]
    pub order: Option<String>,
    pub text: String,
}

#[derive(Args, Debug)]
pub struct PaidArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    /// YYYY-MM-DD the client confirmed the settlement, default today
    #[arg(long)]
    pub date: Option<String>,
    /// Final amount when it differs from the recorded price
    #[arg(long)]
    pub amount: Option<String>,
    /// YYYY-MM-DD: count the warranty from this date, not the confirmation date
    #[arg(long)]
    pub warranty_start: Option<String>,
    /// YYYY-MM-DD: the platform paid JC out on this date (also valid later, on a paid or archived order)
    #[arg(long)]
    pub received: Option<String>,
}

#[derive(Args, Debug)]
pub struct ScorecardArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    #[arg(long)]
    pub decisions: i64,
    #[arg(long)]
    pub repeat_questions: i64,
    #[arg(long)]
    pub cleanups: i64,
    #[arg(long)]
    pub report_reworks: i64,
    /// 1..5
    #[arg(long)]
    pub score: i64,
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Args, Debug)]
pub struct ArchiveArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    #[arg(long)]
    pub yes: bool,
    #[arg(long)]
    pub before_warranty_end: bool,
    #[arg(long)]
    pub no_scorecard: bool,
    /// Delete the directory instead of moving it
    #[arg(long)]
    pub purge: bool,
    /// List every dirty and large file, not the first 10
    #[arg(long)]
    pub full: bool,
}

#[derive(Args, Debug)]
pub struct CancelArgs {
    pub key: Option<String>,
    /// Same as the positional, for callers that prefer a flag
    #[arg(long, conflicts_with = "key")]
    pub order: Option<String>,
    #[arg(long)]
    pub reason: String,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct DeleteArgs {
    pub slug: String,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Subcommand, Debug)]
pub enum PackageCmd {
    /// Write the zip from the manifest (and optionally the manifest from the directory), then check
    Build(PackageBuildArgs),
    /// Validate layout, manifest, directory and zip; record the check
    Check(PackageIdArgs),
    /// Upload the checked zip and record the link
    Upload(PackageUploadArgs),
    /// Record a package sent by hand (phone, other)
    Sent(PackageSentArgs),
    /// Remove a package that was never sent (row, directory, manifest, zip)
    Drop(PackageDropArgs),
    /// Packages of an order
    Ls(KeyArg),
}

impl PackageCmd {
    fn name(&self) -> &'static str {
        match self {
            PackageCmd::Build(_) => "build",
            PackageCmd::Check(_) => "check",
            PackageCmd::Upload(_) => "upload",
            PackageCmd::Sent(_) => "sent",
            PackageCmd::Drop(_) => "drop",
            PackageCmd::Ls(_) => "ls",
        }
    }
}

#[derive(ValueEnum, Debug, Clone, Copy)]
#[clap(rename_all = "snake_case")]
pub enum KindArg {
    Full,
    Preview,
}

#[derive(ValueEnum, Debug, Clone, Copy)]
#[clap(rename_all = "snake_case")]
pub enum ChannelArg {
    Phone,
    Other,
}

#[derive(Args, Debug)]
pub struct PackageBuildArgs {
    /// Order slug or #id, or omit to resolve from the working directory
    #[arg(long)]
    pub order: Option<String>,
    pub package_id: String,
    #[arg(long, value_enum, default_value = "full")]
    pub kind: KindArg,
    /// Derive the manifest from the package directory
    #[arg(long)]
    pub write_manifest: bool,
    /// Directory prefix (ending in /) whose files keep client-derived names; repeatable, with --write-manifest
    #[arg(long = "client-named", requires = "write_manifest")]
    pub client_named: Vec<String>,
}

#[derive(Args, Debug)]
pub struct PackageIdArgs {
    #[arg(long)]
    pub order: Option<String>,
    pub package_id: String,
}

#[derive(Args, Debug)]
pub struct PackageUploadArgs {
    #[arg(long)]
    pub order: Option<String>,
    pub package_id: String,
    /// Uploader for this upload: baidupcs, s3:<name> or folder:<name> (default: delivery.uploader)
    #[arg(long)]
    pub uploader: Option<String>,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct PackageDropArgs {
    #[arg(long)]
    pub order: Option<String>,
    pub package_id: String,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct PackageSentArgs {
    #[arg(long)]
    pub order: Option<String>,
    pub package_id: String,
    #[arg(long, value_enum)]
    pub channel: ChannelArg,
    #[arg(long)]
    pub note: Option<String>,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Subcommand, Debug)]
pub enum ArtifactCmd {
    /// Upload one file
    Upload(ArtifactUploadArgs),
    /// Artifacts of an order
    Ls(KeyArg),
}

impl ArtifactCmd {
    fn name(&self) -> &'static str {
        match self {
            ArtifactCmd::Upload(_) => "upload",
            ArtifactCmd::Ls(_) => "ls",
        }
    }
}

#[derive(Args, Debug)]
pub struct ArtifactUploadArgs {
    #[arg(long)]
    pub order: Option<String>,
    pub file: String,
    /// Uploader for this upload: baidupcs, s3:<name> or folder:<name> (default: delivery.uploader)
    #[arg(long)]
    pub uploader: Option<String>,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct MigrateArgs {
    /// v1 database (default: gig.db next to the v2 database)
    #[arg(long)]
    pub from: Option<String>,
    /// v2 database to create (default: the configured v2 path)
    #[arg(long)]
    pub to: Option<String>,
    #[arg(long)]
    pub dry_run: bool,
    /// OLD=NEW path prefix rewrite for dev_path / archive_path; repeatable
    #[arg(long = "fix-path")]
    pub fix_paths: Vec<String>,
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    #[arg(long)]
    pub fix: bool,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCmd {
    /// Print the whole effective config, defaults included (no secrets)
    Show,
    /// Print one value (dot notation)
    Get { key: String },
    /// Set one value
    Set { key: String, value: String },
    /// Print resolved paths
    Path,
    /// Move v1 secrets out of config.toml into secrets.toml
    SplitSecrets {
        #[arg(long)]
        yes: bool,
    },
}

impl ConfigCmd {
    fn name(&self) -> &'static str {
        match self {
            ConfigCmd::Show => "show",
            ConfigCmd::Get { .. } => "get",
            ConfigCmd::Set { .. } => "set",
            ConfigCmd::Path => "path",
            ConfigCmd::SplitSecrets { .. } => "split-secrets",
        }
    }
}

#[derive(Args, Debug)]
pub struct CompletionArgs {
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

#[derive(Args, Debug, Default)]
pub struct TuiArgs {
    /// Dashboard theme: auto follows the terminal's background, or a
    /// built-in or themes/<name>.toml file pins one ([tui] theme, default auto)
    #[arg(long, value_name = "NAME|auto")]
    pub theme: Option<String>,
    /// Text labels without Nerd Font glyphs, in the dashboard and in the
    /// views printed on a terminal (after the command: `gig ls --no-icons`;
    /// [tui] icons = false)
    #[arg(long, global = true)]
    pub no_icons: bool,
    /// Auto-refresh period in seconds, 0 disables ([tui] refresh_seconds, default 2)
    #[arg(long, value_name = "SECONDS")]
    pub refresh: Option<u64>,
    /// Mouse clicks and wheel ([tui] mouse, default on)
    #[arg(long, overrides_with = "no_mouse")]
    pub mouse: bool,
    /// Leave the mouse to the terminal for native text selection ([tui] mouse = false)
    #[arg(long, overrides_with = "mouse")]
    pub no_mouse: bool,
    /// Print the available theme names, one per line, and exit
    #[arg(long)]
    pub list_themes: bool,
}

impl TuiArgs {
    /// Only flags actually given override the config.
    pub fn opts(&self) -> gig_tui::Opts {
        gig_tui::Opts {
            theme: self.theme.clone(),
            icons: self.no_icons.then_some(false),
            refresh_seconds: self.refresh,
            mouse: if self.no_mouse {
                Some(false)
            } else {
                self.mouse.then_some(true)
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn mouse(args: &[&str]) -> Option<bool> {
        let cli = Cli::try_parse_from([&["gig", "tui"], args].concat()).unwrap();
        match cli.command {
            Some(Command::Tui(t)) => t.opts().mouse,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn theme_takes_auto_and_light_is_gone() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["gig", "tui"], args].concat());
        let theme = |args: &[&str]| match parse(args).unwrap().command {
            Some(Command::Tui(t)) => t.opts().theme,
            other => panic!("{other:?}"),
        };
        assert_eq!(theme(&[]), None);
        assert_eq!(theme(&["--theme", "auto"]).as_deref(), Some("auto"));
        assert_eq!(theme(&["--theme", "nord"]).as_deref(), Some("nord"));
        let err = parse(&["--light"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
    }

    #[test]
    fn no_icons_goes_after_any_command() {
        let icons_off = |args: &[&str]| {
            Cli::try_parse_from([&["gig"], args].concat())
                .unwrap()
                .tui
                .no_icons
        };
        assert!(icons_off(&["ls", "--no-icons"]));
        assert!(icons_off(&["package", "ls", "x", "--no-icons"]));
        assert!(icons_off(&["--no-icons"]));
        assert!(!icons_off(&["ls"]));
        match Cli::try_parse_from(["gig", "tui", "--no-icons"])
            .unwrap()
            .command
        {
            Some(Command::Tui(t)) => assert_eq!(t.opts().icons, Some(false)),
            other => panic!("{other:?}"),
        }
        // Top-level flags conflict with subcommands, as `--json` does.
        assert!(Cli::try_parse_from(["gig", "--no-icons", "ls"]).is_err());
    }

    #[test]
    fn mouse_flags_override_only_when_given() {
        assert_eq!(mouse(&[]), None);
        assert_eq!(mouse(&["--mouse"]), Some(true));
        assert_eq!(mouse(&["--no-mouse"]), Some(false));
        // The last one wins.
        assert_eq!(mouse(&["--no-mouse", "--mouse"]), Some(true));
        assert_eq!(mouse(&["--mouse", "--no-mouse"]), Some(false));
    }
}
