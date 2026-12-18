// docs/v2/SPEC.md section 5 defines these commands and flags; change both
// together. Help text goes in `about`/`help` attributes: the repo keeps no
// doc comments, and clap would print one as help.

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
    // Bare `gig` opens the dashboard, so it takes the flags of `gig tui`.
    #[command(flatten)]
    pub tui: TuiArgs,
    #[arg(
        long,
        global = true,
        help = "Print the JSON document even on a terminal (after the command: `gig ls --json`)"
    )]
    pub json: bool,
}

// The command surface before bare `gig` opened the dashboard: a subcommand
// is required and there are no top-level flags. Bare `gig` without a
// terminal parses with this so agents see exactly the old error.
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
    #[command(subcommand, about = "Pre-order drafts: notes in a hidden directory")]
    Draft(DraftCmd),
    #[command(about = "Register an order and scaffold its project directory")]
    New(NewArgs),
    #[command(about = "List orders with their next action")]
    Ls(LsArgs),
    #[command(about = "Everything about one order")]
    Show(KeyArg),
    #[command(about = "queued -> in_progress (or delivered -> in_progress for a revision)")]
    Start(KeyArg),
    #[command(about = "Record a requirement change")]
    Change(ChangeArgs),
    #[command(about = "Set the price with a reason")]
    Price(PriceArgs),
    #[command(about = "Append a timestamped note")]
    Note(NoteArgs),
    #[command(
        about = "The client confirmed the settlement (delivered -> paid; starts the warranty), or the platform payout arrived (--received)"
    )]
    Paid(PaidArgs),
    #[command(about = "Record the per-order scorecard")]
    Scorecard(ScorecardArgs),
    #[command(about = "Move the project to the archive root (dry run without --yes)")]
    Archive(ArchiveArgs),
    #[command(about = "queued | in_progress -> cancelled")]
    Cancel(CancelArgs),
    #[command(about = "Print the order's directory")]
    Cd(KeyArg),
    #[command(about = "Delete an order row (files untouched)")]
    Delete(DeleteArgs),
    #[command(subcommand, about = "Client packages: build, check, upload, sent, ls")]
    Package(PackageCmd),
    #[command(subcommand, about = "Single files shared outside a package")]
    Artifact(ArtifactCmd),
    #[command(about = "Convert a v1 database into the v2 database")]
    Migrate(MigrateArgs),
    #[command(about = "Consistency checks")]
    Doctor(DoctorArgs),
    #[command(subcommand, about = "Read or change config.toml")]
    Config(ConfigCmd),
    #[command(about = "Copy the database into the backups directory")]
    Backup,
    #[command(about = "Print a shell completion script")]
    Completion(CompletionArgs),
    #[command(about = "Terminal dashboard for humans (not JSON); same as bare `gig`")]
    Tui(TuiArgs),
    #[command(about = "Print the version")]
    Version,
}

#[derive(Args, Debug, Clone)]
pub struct KeyArg {
    #[arg(help = "Order slug or #id; resolved from the working directory when omitted")]
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
}

impl KeyArg {
    pub fn get(&self) -> Option<&str> {
        self.order.as_deref().or(self.key.as_deref())
    }
}

#[derive(Subcommand, Debug)]
pub enum DraftCmd {
    #[command(about = "Create a draft and its NOTES.md")]
    New(DraftNewArgs),
    #[command(about = "List open drafts")]
    Ls(DraftLsArgs),
    #[command(about = "Snapshot the notes into the database and delete the directory")]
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
    #[arg(long, help = "Major units, up to two decimals (800 or 800.50)")]
    pub price: Option<String>,
    #[arg(long)]
    pub currency: Option<String>,
    #[arg(long)]
    pub cut_ratio: Option<f64>,
    #[arg(
        long = "type",
        value_name = "PROJECT_TYPE",
        value_enum,
        value_delimiter = ',',
        default_value = "custom",
        help = "Main type first; each further type adds its AGENTS.md section (tool,cv_ml)"
    )]
    pub project_types: Vec<ProjectTypeArg>,
    #[arg(
        long,
        help = "Original materials (usually /mnt/virtiofs/<id>/); read-only"
    )]
    pub material: Option<String>,
    #[arg(long)]
    pub platform: Option<String>,
    #[arg(long)]
    pub external_id: Option<String>,
    #[arg(
        long,
        help = "Verbatim acceptance message; @FILE reads a file, - reads stdin"
    )]
    pub client_words: Option<String>,
    #[arg(
        long,
        help = "Promote the draft with the same slug (its notes go into JOB.md)"
    )]
    pub from_draft: bool,
    #[arg(long, help = "Register an existing directory as is")]
    pub adopt: bool,
    #[arg(
        long,
        value_enum,
        requires = "adopt",
        help = "Initial status for an adopted order"
    )]
    pub status: Option<StatusArg>,
    #[arg(long, help = "Register only; create no files")]
    pub no_scaffold: bool,
}

#[derive(Args, Debug)]
pub struct LsArgs {
    #[arg(short, long, help = "Include archived and cancelled orders")]
    pub all: bool,
}

#[derive(Args, Debug)]
pub struct ChangeArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
    #[arg(long)]
    pub desc: String,
    #[arg(long, default_value = "0", help = "Major units; may be negative")]
    pub price_delta: String,
}

#[derive(Args, Debug)]
pub struct PriceArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
    #[arg(long)]
    pub amount: String,
    #[arg(long)]
    pub reason: String,
}

#[derive(Args, Debug)]
pub struct NoteArgs {
    #[arg(
        long,
        help = "Order slug or #id; resolved from the working directory when omitted"
    )]
    pub order: Option<String>,
    pub text: String,
}

#[derive(Args, Debug)]
pub struct PaidArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
    #[arg(
        long,
        help = "YYYY-MM-DD the client confirmed the settlement, default today"
    )]
    pub date: Option<String>,
    #[arg(long, help = "Final amount when it differs from the recorded price")]
    pub amount: Option<String>,
    #[arg(
        long,
        help = "YYYY-MM-DD: count the warranty from this date, not the confirmation date"
    )]
    pub warranty_start: Option<String>,
    #[arg(
        long,
        help = "YYYY-MM-DD: the platform paid JC out on this date (also valid later, on a paid or archived order)"
    )]
    pub received: Option<String>,
}

#[derive(Args, Debug)]
pub struct ScorecardArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
    #[arg(long)]
    pub decisions: i64,
    #[arg(long)]
    pub repeat_questions: i64,
    #[arg(long)]
    pub cleanups: i64,
    #[arg(long)]
    pub report_reworks: i64,
    #[arg(long, help = "1..5")]
    pub score: i64,
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Args, Debug)]
pub struct ArchiveArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
    pub order: Option<String>,
    #[arg(long)]
    pub yes: bool,
    #[arg(long)]
    pub before_warranty_end: bool,
    #[arg(long)]
    pub no_scorecard: bool,
    #[arg(long, help = "Delete the directory instead of moving it")]
    pub purge: bool,
    #[arg(long, help = "List every dirty and large file, not the first 10")]
    pub full: bool,
}

#[derive(Args, Debug)]
pub struct CancelArgs {
    pub key: Option<String>,
    #[arg(
        long,
        conflicts_with = "key",
        help = "Same as the positional, for callers that prefer a flag"
    )]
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
    #[command(
        about = "Write the zip from the manifest (and optionally the manifest from the directory), then check"
    )]
    Build(PackageBuildArgs),
    #[command(about = "Validate layout, manifest, directory and zip; record the check")]
    Check(PackageIdArgs),
    #[command(about = "Upload the checked zip and record the link")]
    Upload(PackageUploadArgs),
    #[command(about = "Record a package sent by hand (phone, other)")]
    Sent(PackageSentArgs),
    #[command(about = "Remove a package that was never sent (row, directory, manifest, zip)")]
    Drop(PackageDropArgs),
    #[command(about = "Packages of an order")]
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
    #[arg(
        long,
        help = "Order slug or #id, or omit to resolve from the working directory"
    )]
    pub order: Option<String>,
    pub package_id: String,
    #[arg(long, value_enum, default_value = "full")]
    pub kind: KindArg,
    #[arg(long, help = "Derive the manifest from the package directory")]
    pub write_manifest: bool,
    #[arg(
        long = "client-named",
        requires = "write_manifest",
        help = "Directory prefix (ending in /) whose files keep client-derived names; repeatable, with --write-manifest"
    )]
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
    #[arg(
        long,
        help = "Uploader for this upload: baidupcs, s3:<name> or folder:<name> (default: delivery.uploader)"
    )]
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
    #[command(about = "Upload one file")]
    Upload(ArtifactUploadArgs),
    #[command(about = "Artifacts of an order")]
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
    #[arg(
        long,
        help = "Uploader for this upload: baidupcs, s3:<name> or folder:<name> (default: delivery.uploader)"
    )]
    pub uploader: Option<String>,
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct MigrateArgs {
    #[arg(long, help = "v1 database (default: gig.db next to the v2 database)")]
    pub from: Option<String>,
    #[arg(long, help = "v2 database to create (default: the configured v2 path)")]
    pub to: Option<String>,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(
        long = "fix-path",
        help = "OLD=NEW path prefix rewrite for dev_path / archive_path; repeatable"
    )]
    pub fix_paths: Vec<String>,
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    #[arg(long)]
    pub fix: bool,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCmd {
    #[command(about = "Print the whole effective config, defaults included (no secrets)")]
    Show,
    #[command(about = "Print one value (dot notation)")]
    Get { key: String },
    #[command(about = "Set one value")]
    Set { key: String, value: String },
    #[command(about = "Print resolved paths")]
    Path,
    #[command(about = "Move v1 secrets out of config.toml into secrets.toml")]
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
    #[arg(
        long,
        value_name = "NAME|auto",
        help = "Dashboard theme: auto follows the terminal's background, or a built-in or themes/<name>.toml file pins one ([tui] theme, default auto)"
    )]
    pub theme: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Text labels without Nerd Font glyphs, in the dashboard and in the views printed on a terminal (after the command: `gig ls --no-icons`; [tui] icons = false)"
    )]
    pub no_icons: bool,
    #[arg(
        long,
        value_name = "SECONDS",
        help = "Auto-refresh period in seconds, 0 disables ([tui] refresh_seconds, default 2)"
    )]
    pub refresh: Option<u64>,
    #[arg(
        long,
        overrides_with = "no_mouse",
        help = "Mouse clicks and wheel ([tui] mouse, default on)"
    )]
    pub mouse: bool,
    #[arg(
        long,
        overrides_with = "mouse",
        help = "Leave the mouse to the terminal for native text selection ([tui] mouse = false)"
    )]
    pub no_mouse: bool,
    #[arg(long, help = "Print the available theme names, one per line, and exit")]
    pub list_themes: bool,
}

impl TuiArgs {
    // A flag not given stays None, so the [tui] value in config.toml stands.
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
