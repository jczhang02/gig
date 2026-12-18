use super::git;
use crate::config::Config;
use crate::models::{Order, ProjectType};
use crate::templates;
use crate::{clock, Error, Field, Result};
use std::path::{Path, PathBuf};

pub struct Scaffolded {
    pub created: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

// Draft notes are embedded under a `##` heading in JOB.md: drop the notes'
// own title line and push every other heading one level down.
pub fn demote_notes(notes: &str) -> String {
    let mut out = Vec::new();
    for (i, line) in notes.lines().enumerate() {
        if i == 0 && line.starts_with("# ") {
            continue;
        }
        if line.starts_with('#') {
            out.push(format!("#{line}"));
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n").trim().to_string()
}

// `cut_ratio_stated` is false when the order took the configured default,
// so QUOTE.md marks the ratio "(to fill)" instead of stating it as JC's.
pub fn template_context(
    order: &Order,
    draft_notes: Option<&str>,
    warranty_days: i64,
    cut_ratio_stated: bool,
) -> serde_json::Value {
    let draft_notes = draft_notes.map(demote_notes);
    serde_json::json!({
        "slug": order.slug,
        "title": order.title,
        "project_type": order.project_type.as_str(),
        "material_path": order.material_path,
        "platform": order.platform,
        "external_id": order.external_id,
        "currency": order.currency,
        "price": order.price,
        "cut_ratio": order.cut_ratio,
        "cut_ratio_stated": cut_ratio_stated,
        "client_words": order.client_words,
        "dev_path": order.dev_path,
        "today": clock::today(),
        "draft_notes": draft_notes,
        "warranty_days": warranty_days,
    })
}

// Refuses an existing `dev_path`, so a project is never written over.
pub fn create(
    config: &Config,
    order: &Order,
    project_types: &[ProjectType],
    draft_notes: Option<&str>,
    cut_ratio_stated: bool,
) -> Result<Scaffolded> {
    let dev_path = PathBuf::from(
        order
            .dev_path
            .as_deref()
            .ok_or_else(|| Error::InvalidState("order has no dev_path".into()))?,
    );
    if dev_path.exists() {
        return Err(Error::InvalidInput(format!(
            "{} already exists; use --adopt to register an existing directory",
            dev_path.display()
        ))
        .at(Field::Slug));
    }
    let tdir = &config.general.templates_dir;
    let missing = templates::missing(tdir);
    if !missing.is_empty() {
        return Err(Error::Config(format!(
            "templates missing from {}: {}",
            tdir.display(),
            missing.join(", ")
        )));
    }
    let ctx = template_context(
        order,
        draft_notes,
        config.general.warranty_days,
        cut_ratio_stated,
    );
    let types: Vec<&str> = project_types.iter().map(|t| t.as_str()).collect();
    let agents = templates::render_agents(tdir, &types, &ctx)?;
    // Everything is rendered before the directory exists, so a broken
    // template leaves no half-made project to block the retry.
    let mut files = vec![
        (".gig/JOB.md", templates::render(tdir, "JOB.md.j2", &ctx)?),
        (
            ".gig/QUOTE.md",
            templates::render(tdir, "QUOTE.md.j2", &ctx)?,
        ),
        ("AGENTS.md", agents.text),
        ("README.md", templates::render(tdir, "README.md.j2", &ctx)?),
        (".gitignore", templates::render(tdir, "gitignore", &ctx)?),
    ];
    // Optional, like the typed AGENTS template.
    if tdir.join("gitattributes").is_file() {
        files.push((
            ".gitattributes",
            templates::render(tdir, "gitattributes", &ctx)?,
        ));
    }
    let mut created = Vec::new();
    std::fs::create_dir_all(dev_path.join(".gig"))
        .map_err(|e| Error::PathUnavailable(dev_path.join(".gig"), e))?;
    for (target, text) in files {
        let p = dev_path.join(target);
        std::fs::write(&p, text).map_err(|e| Error::PathUnavailable(p.clone(), e))?;
        created.push(p);
    }
    for dir in ["data", "references"] {
        let p = dev_path.join(dir);
        std::fs::create_dir_all(&p).map_err(|e| Error::PathUnavailable(p.clone(), e))?;
        created.push(p);
    }
    let mut warnings = agents.warnings;
    match git().arg("init").arg("-q").current_dir(&dev_path).output() {
        Ok(out) if out.status.success() => {
            let _ = git()
                .args([
                    "-C",
                    &dev_path.to_string_lossy(),
                    "checkout",
                    "-q",
                    "-B",
                    "main",
                ])
                .output();
        }
        Ok(out) => warnings.push(format!(
            "git init failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(e) => warnings.push(format!(
            "git not available ({e}); repository not initialised"
        )),
    }
    Ok(Scaffolded { created, warnings })
}

pub fn adoption_warnings(dev_path: &Path) -> Vec<String> {
    let mut w = Vec::new();
    for f in [".gig/JOB.md", ".gig/QUOTE.md"] {
        if !dev_path.join(f).is_file() {
            w.push(format!("{f} is missing"));
        }
    }
    if !dev_path.join(".git").exists() {
        w.push("not a git repository".into());
    }
    w
}

#[cfg(test)]
pub(crate) fn write_test_templates(dir: &Path) {
    std::fs::write(
        dir.join("NOTES.md.j2"),
        "# {{ slug }}\n\nmaterial: {{ material_path }}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("JOB.md.j2"),
        "# {{ title }}\n\n- slug: {{ slug }}\n{% if draft_notes %}\n## Draft notes\n\n{{ draft_notes }}{% endif %}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("QUOTE.md.j2"),
        "# Quote\n\n- price: {{ currency }} {{ price }}\n- accepted: {{ today }}\n- cut: {% if cut_ratio_stated %}{{ cut_ratio }}{% else %}(to fill; default {{ cut_ratio }}){% endif %}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("AGENTS.md.j2"),
        "# Agents\n\nRead .gig/JOB.md first.\n",
    )
    .unwrap();
    std::fs::write(dir.join("README.md.j2"), "# {{ title }}\n").unwrap();
    std::fs::write(dir.join("gitignore"), ".venv/\ndelivery/\n.scratch/\n").unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demotes_headings_and_drops_title() {
        let notes = "# slug: T\n\n- a\n\n## 客户原话\n\nx\n\n### deeper\n";
        assert_eq!(
            demote_notes(notes),
            "- a\n\n### 客户原话\n\nx\n\n#### deeper"
        );
    }

    fn skill_templates() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skill/partjob/templates")
    }

    // Before several types, AGENTS.md was the one template
    // `agents_template` picks, rendered whole; one type still is.
    #[test]
    fn one_type_renders_agents_md_as_before_with_the_skill_templates() {
        use crate::services::{orders, Ctx};
        let root = tempfile::tempdir().unwrap();
        let mut ctx = Ctx::for_test(root.path());
        let tdir = skill_templates();
        ctx.config.general.templates_dir = tdir.clone();
        for t in ProjectType::ALL {
            let slug = format!("one-{}", t.as_str().replace('_', "-"));
            let created = orders::new(
                &ctx,
                &orders::NewOrderInput {
                    slug: &slug,
                    title: "One",
                    price_minor: Some(80000),
                    currency: None,
                    cut_ratio: Some(0.6),
                    project_types: &[*t],
                    material_path: Some("/mnt/virtiofs/000001"),
                    platform: None,
                    external_id: None,
                    client_words: Some("ok"),
                    from_draft: false,
                    adopt: false,
                    adopt_status: None,
                    no_scaffold: false,
                },
            )
            .unwrap();
            let before = templates::render(
                &tdir,
                &templates::agents_template(&tdir, t.as_str()).to_string_lossy(),
                &template_context(&created.order, None, ctx.config.general.warranty_days, true),
            )
            .unwrap();
            let agents = root.path().join("dev").join(&slug).join("AGENTS.md");
            assert_eq!(std::fs::read_to_string(agents).unwrap(), before, "{t}");
        }
    }

    #[test]
    fn tool_and_cv_ml_render_both_sections_from_the_skill_templates() {
        use crate::services::{orders, Ctx};
        let root = tempfile::tempdir().unwrap();
        let mut ctx = Ctx::for_test(root.path());
        ctx.config.general.templates_dir = skill_templates();
        orders::new(
            &ctx,
            &orders::NewOrderInput {
                slug: "mixed",
                title: "Mixed",
                price_minor: None,
                currency: None,
                cut_ratio: None,
                project_types: &[ProjectType::Tool, ProjectType::CvMl],
                material_path: None,
                platform: None,
                external_id: None,
                client_words: None,
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: false,
            },
        )
        .unwrap();
        let agents = std::fs::read_to_string(root.path().join("dev/mixed/AGENTS.md")).unwrap();
        let at = |h: &str| {
            let found: Vec<_> = agents.match_indices(h).collect();
            assert_eq!(found.len(), 1, "{h} in\n{agents}");
            found[0].0
        };
        assert!(at("\n## Tool projects\n") < at("\n## CV / ML projects\n"));
        assert!(at("\n## CV / ML projects\n") < at("\n## Project-specific\n"));
        assert_eq!(at("# Project instructions\n"), 0);
    }
}
