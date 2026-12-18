// Project files are rendered from templates on disk (`general.templates_dir`),
// never from strings compiled into the binary, so the skill can edit them.

use crate::{Error, Field, Result};
use minijinja::Environment;
use std::path::{Path, PathBuf};

// `AGENTS.<type>.md.j2` is optional per type, so it is not listed.
pub const REQUIRED: &[&str] = &[
    "NOTES.md.j2",
    "JOB.md.j2",
    "QUOTE.md.j2",
    "AGENTS.md.j2",
    "README.md.j2",
    "gitignore",
];

pub fn missing(templates_dir: &Path) -> Vec<String> {
    REQUIRED
        .iter()
        .filter(|name| !templates_dir.join(name).is_file())
        .map(|s| s.to_string())
        .collect()
}

pub fn render(templates_dir: &Path, name: &str, ctx: &serde_json::Value) -> Result<String> {
    let path = templates_dir.join(name);
    let source = std::fs::read_to_string(&path)
        .map_err(|e| Error::Config(format!("template {} not readable ({e})", path.display())))?;
    let mut env = Environment::new();
    env.set_keep_trailing_newline(true);
    env.add_template(name, &source)?;
    let tmpl = env.get_template(name)?;
    Ok(tmpl.render(ctx)?)
}

pub fn agents_template(templates_dir: &Path, project_type: &str) -> PathBuf {
    let typed = format!("AGENTS.{project_type}.md.j2");
    if templates_dir.join(&typed).is_file() {
        PathBuf::from(typed)
    } else {
        PathBuf::from("AGENTS.md.j2")
    }
}

pub struct Agents {
    pub text: String,
    pub warnings: Vec<String>,
}

// A mixed order (a tool whose core is image recognition) needs the rules of
// each of its types. Every typed template repeats the shared sections, so the
// first type's file is kept whole, which leaves one type's output as it
// always was, and each further type adds only the `##` sections the file
// lacks.
pub fn render_agents(
    templates_dir: &Path,
    project_types: &[&str],
    ctx: &serde_json::Value,
) -> Result<Agents> {
    let Some((first, rest)) = project_types.split_first() else {
        return Err(Error::InvalidInput("no project type given".into()).at(Field::ProjectType));
    };
    let template = agents_template(templates_dir, first);
    let mut text = render(templates_dir, &template.to_string_lossy(), ctx)?;
    let mut warnings = Vec::new();
    for t in rest {
        let template = agents_template(templates_dir, t);
        let theirs = render(templates_dir, &template.to_string_lossy(), ctx)?;
        match add_sections(&text, &theirs) {
            Some(merged) => text = merged,
            None => warnings.push(format!(
                "{t} added nothing to AGENTS.md: {} has no section the file lacks",
                template.display()
            )),
        }
    }
    Ok(Agents { text, warnings })
}

struct Section<'a> {
    heading: Option<&'a str>,
    text: &'a str,
}

// The pieces concatenate back to `doc` byte for byte; a `## ` line inside a
// code fence is text, not a heading.
fn sections(doc: &str) -> Vec<Section<'_>> {
    let mut out = Vec::new();
    let mut heading = None;
    let mut start = 0;
    let mut at = 0;
    let mut fenced = false;
    for line in doc.split_inclusive('\n') {
        if line.starts_with("```") {
            fenced = !fenced;
        }
        if !fenced && line.starts_with("## ") {
            out.push(Section {
                heading,
                text: &doc[start..at],
            });
            heading = Some(line.trim_end());
            start = at;
        }
        at += line.len();
    }
    out.push(Section {
        heading,
        text: &doc[start..],
    });
    out
}

// Each new section lands just before the next heading both files share
// (`## Project-specific` in the skill's templates), so the type sections
// stay together in the order given; with no shared heading after it, at the
// end. None when `theirs` has no section `doc` lacks.
fn add_sections(doc: &str, theirs: &str) -> Option<String> {
    let ours = sections(doc);
    let known: Vec<&str> = ours.iter().filter_map(|s| s.heading).collect();
    let theirs = sections(theirs);
    let is_new = |s: &Section| s.heading.is_some_and(|h| !known.contains(&h));
    let mut placed: Vec<(Option<&str>, &str)> = Vec::new();
    for (i, s) in theirs.iter().enumerate() {
        if !is_new(s) {
            continue;
        }
        let anchor = theirs[i + 1..]
            .iter()
            .filter_map(|n| n.heading)
            .find(|h| known.contains(h));
        placed.push((anchor, s.text.trim_end_matches('\n')));
    }
    if placed.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut anchored: Vec<&str> = Vec::new();
    for s in &ours {
        if let Some(h) = s.heading.filter(|h| !anchored.contains(h)) {
            anchored.push(h);
            for (_, text) in placed.iter().filter(|(a, _)| *a == Some(h)) {
                out.push_str(text);
                out.push_str("\n\n");
            }
        }
        out.push_str(s.text);
    }
    let tail: Vec<&str> = placed
        .iter()
        .filter(|(a, _)| a.is_none())
        .map(|(_, text)| *text)
        .collect();
    if tail.is_empty() {
        return Some(out);
    }
    let mut out = out.trim_end_matches('\n').to_string();
    for text in tail {
        out.push_str("\n\n");
        out.push_str(text);
    }
    out.push('\n');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("JOB.md.j2"),
            "# {{ title }}\n\n{{ slug }}\n",
        )
        .unwrap();
        let out = render(
            dir.path(),
            "JOB.md.j2",
            &serde_json::json!({"title": "T", "slug": "s"}),
        )
        .unwrap();
        assert_eq!(out, "# T\n\ns\n");
        assert!(missing(dir.path()).contains(&"QUOTE.md.j2".to_string()));
        assert_eq!(
            agents_template(dir.path(), "tool"),
            PathBuf::from("AGENTS.md.j2")
        );
        std::fs::write(dir.path().join("AGENTS.tool.md.j2"), "").unwrap();
        assert_eq!(
            agents_template(dir.path(), "tool"),
            PathBuf::from("AGENTS.tool.md.j2")
        );
    }

    fn agents_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write(
            "AGENTS.md.j2",
            "# P\n\n- base\n\n## Project-specific\n\n- base specific\n",
        );
        write(
            "AGENTS.tool.md.j2",
            "# P\n\n- tool base\n\n## Tool projects\n\n- t\n\n## Project-specific\n\n- tool specific\n",
        );
        write(
            "AGENTS.cv_ml.md.j2",
            "# P\n\n- cv base\n\n## CV / ML projects\n\n- c {{ material_path }}\n\n## Project-specific\n\n- cv specific\n",
        );
        dir
    }

    fn agents(dir: &Path, types: &[&str]) -> Agents {
        render_agents(dir, types, &serde_json::json!({"material_path": "/mnt/m"})).unwrap()
    }

    #[test]
    fn one_type_renders_its_template_unchanged() {
        let dir = agents_dir();
        let ctx = serde_json::json!({"material_path": "/mnt/m"});
        for t in ["tool", "cv_ml", "custom"] {
            let template = agents_template(dir.path(), t);
            let whole = render(dir.path(), &template.to_string_lossy(), &ctx).unwrap();
            let one = agents(dir.path(), &[t]);
            assert_eq!(one.text, whole, "{t}");
            assert!(one.warnings.is_empty(), "{t}: {:?}", one.warnings);
        }
    }

    #[test]
    fn further_types_add_their_sections_in_the_order_given() {
        let dir = agents_dir();
        let both = agents(dir.path(), &["tool", "cv_ml"]);
        assert_eq!(
            both.text,
            "# P\n\n- tool base\n\n## Tool projects\n\n- t\n\n## CV / ML projects\n\n- c /mnt/m\n\n## Project-specific\n\n- tool specific\n"
        );
        assert!(both.warnings.is_empty(), "{:?}", both.warnings);
        let swapped = agents(dir.path(), &["cv_ml", "tool"]);
        assert_eq!(
            swapped.text,
            "# P\n\n- cv base\n\n## CV / ML projects\n\n- c /mnt/m\n\n## Tool projects\n\n- t\n\n## Project-specific\n\n- cv specific\n"
        );
    }

    // `data_processing` and `custom` share the base template, which has no
    // section of its own; as a further type it adds nothing and says so.
    #[test]
    fn a_type_without_a_section_of_its_own_adds_nothing() {
        let dir = agents_dir();
        let generic_first = agents(dir.path(), &["custom", "cv_ml"]);
        assert_eq!(
            generic_first.text,
            "# P\n\n- base\n\n## CV / ML projects\n\n- c /mnt/m\n\n## Project-specific\n\n- base specific\n"
        );
        let generic_after = agents(dir.path(), &["tool", "custom"]);
        assert_eq!(generic_after.text, agents(dir.path(), &["tool"]).text);
        assert_eq!(
            generic_after.warnings,
            vec!["custom added nothing to AGENTS.md: AGENTS.md.j2 has no section the file lacks"]
        );
    }

    #[test]
    fn a_section_no_shared_heading_follows_goes_last() {
        let dir = agents_dir();
        std::fs::write(
            dir.path().join("AGENTS.research_writing.md.j2"),
            "# P\n\n## Writing projects\n\n- w\n\n```md\n## not a heading\n```\n",
        )
        .unwrap();
        let both = agents(dir.path(), &["tool", "research_writing"]);
        assert_eq!(
            both.text,
            "# P\n\n- tool base\n\n## Tool projects\n\n- t\n\n## Project-specific\n\n- tool specific\n\n## Writing projects\n\n- w\n\n```md\n## not a heading\n```\n"
        );
    }
}
