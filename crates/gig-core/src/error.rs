use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid state: {0}")]
    InvalidState(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("unsafe package: {0}")]
    UnsafePackage(String),

    #[error("package must be checked first: {0}")]
    NeedsCheck(String),

    #[error("refusing without --yes: {0}")]
    NeedsYes(String),

    #[error("config error: {0}")]
    Config(String),

    #[error("secrets error: {0}")]
    Secrets(String),

    #[error("upload failed: {0}")]
    Upload(String),

    #[error("legacy database: {0}")]
    LegacyDb(String),

    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("path {0} is not accessible: {1}")]
    PathUnavailable(PathBuf, io::Error),

    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("migration error: {0}")]
    Migration(#[from] refinery::Error),

    #[error("toml parse error: {}", toml_summary(.0))]
    TomlDe(#[from] toml::de::Error),

    #[error("toml serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),

    #[error("template error: {0}")]
    Template(#[from] minijinja::Error),

    // The dashboard shows a refusal under the form field it is about; the
    // field rides along so placement never depends on the wording. Code
    // and message are the wrapped error's, so the CLI prints the same.
    #[error("{error}")]
    Field { field: Field, error: Box<Error> },
}

// The inputs of the services that a dashboard form edits, named after the
// service's parameter rather than a form's label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Slug,
    Title,
    ProjectType,
    Price,
    Amount,
    Date,
    Reason,
    Description,
    PriceDelta,
    Note,
    Decisions,
    RepeatQuestions,
    Cleanups,
    ReportReworks,
    Score,
    Path,
}

impl Field {
    // The service parameter's name, as gig-core's messages word it.
    pub fn name(self) -> &'static str {
        match self {
            Field::Slug => "slug",
            Field::Title => "title",
            Field::ProjectType => "project_type",
            Field::Price => "price",
            Field::Amount => "amount",
            Field::Date => "date",
            Field::Reason => "reason",
            Field::Description => "description",
            Field::PriceDelta => "price_delta",
            Field::Note => "note",
            Field::Decisions => "decisions",
            Field::RepeatQuestions => "repeat_questions",
            Field::Cleanups => "cleanups",
            Field::ReportReworks => "report_reworks",
            Field::Score => "score",
            Field::Path => "path",
        }
    }
}

// toml's Display quotes the offending line of the file, and in
// secrets.toml (or a v1 config.toml) that line is a credential. The place
// and toml's own one-line message are kept, on one line.
pub(crate) fn toml_place(e: &toml::de::Error) -> Option<String> {
    e.span()?;
    let shown = e.to_string();
    let first = shown.lines().next()?;
    first.find("line ").map(|i| first[i..].to_string())
}

fn toml_summary(e: &toml::de::Error) -> String {
    let message = e.message().split_whitespace().collect::<Vec<_>>().join(" ");
    let summary = match toml_place(e) {
        Some(place) => format!("{place}: {message}"),
        None => e
            .to_string()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    };
    // `tui.light` still loads for old files but is not a key to suggest.
    match summary.split_once("expected") {
        Some((head, list)) => format!(
            "{head}expected{}",
            list.replace(", `light`", "").replace("`light`, ", "")
        ),
        None => summary,
    }
}

impl Error {
    // Agents match on this code in the JSON envelope: keep it stable and in
    // sync with docs/v2/SPEC.md.
    pub fn code(&self) -> &'static str {
        match self {
            Error::NotFound(_) => "not_found",
            Error::InvalidState(_) => "invalid_state",
            Error::InvalidInput(_) => "invalid_input",
            Error::UnsafePackage(_) => "unsafe_package",
            Error::NeedsCheck(_) => "needs_check",
            Error::NeedsYes(_) => "needs_yes",
            Error::Config(_) | Error::TomlDe(_) | Error::TomlSer(_) | Error::Template(_) => {
                "config"
            }
            Error::Secrets(_) => "secrets",
            Error::Upload(_) => "upload",
            Error::LegacyDb(_) => "legacy_db",
            Error::Io(_) | Error::PathUnavailable(_, _) => "io",
            Error::Db(_) | Error::Migration(_) => "db",
            Error::Field { error, .. } => error.code(),
        }
    }

    // A second field replaces the first: the error is about one input.
    pub fn at(self, field: Field) -> Error {
        let error = match self {
            Error::Field { error, .. } => error,
            other => Box::new(other),
        };
        Error::Field { field, error }
    }

    pub fn field(&self) -> Option<Field> {
        match self {
            Error::Field { field, .. } => Some(*field),
            _ => None,
        }
    }

    // What to match on: the refusal without the field it is about.
    pub fn inner(&self) -> &Error {
        match self {
            Error::Field { error, .. } => error,
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable() {
        assert_eq!(Error::NotFound("x".into()).code(), "not_found");
        assert_eq!(Error::UnsafePackage("x".into()).code(), "unsafe_package");
        assert_eq!(Error::NeedsYes("x".into()).code(), "needs_yes");
        let io: Error = io::Error::new(io::ErrorKind::NotFound, "nope").into();
        assert_eq!(io.code(), "io");
        assert!(io.to_string().contains("nope"));
    }

    #[test]
    fn a_field_keeps_the_code_and_the_message() {
        let bare = Error::InvalidInput("reason is empty".into());
        let shown = bare.to_string();
        let e = Error::InvalidInput("reason is empty".into()).at(Field::Reason);
        assert_eq!(e.field(), Some(Field::Reason));
        assert_eq!(e.code(), "invalid_input");
        assert_eq!(e.to_string(), shown);
        assert!(matches!(e.inner(), Error::InvalidInput(m) if m == "reason is empty"));
        assert_eq!(bare.field(), None);
        assert!(matches!(bare.inner(), Error::InvalidInput(_)));
        let io: Error = io::Error::new(io::ErrorKind::NotFound, "nope").into();
        let io = io.at(Field::Path);
        assert_eq!((io.code(), io.field()), ("io", Some(Field::Path)));
    }

    #[test]
    fn a_second_field_replaces_the_first() {
        let e = Error::NotFound("draft x".into())
            .at(Field::Path)
            .at(Field::Slug);
        assert_eq!(e.field(), Some(Field::Slug));
        assert!(matches!(e.inner(), Error::NotFound(_)));
        assert_eq!(e.to_string(), "not found: draft x");
    }
}
