use super::{at_spaces, generic, heading, result, str_of, tree, Look, TREE};
use gig_tui::text;
use ratatui::text::{Line, Span};
use serde_json::Value;

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `gig doctor`: a verdict line, then problems and warnings by scope.
pub fn doctor(data: &Value, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let list = |key: &str| {
        data.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let problems = list("problems");
    let warnings = list("warnings");
    let fixed = list("fixed");
    let mut parts = Vec::new();
    if !problems.is_empty() {
        parts.push(count(problems.len(), "problem", "problems"));
    }
    if !warnings.is_empty() {
        parts.push(count(warnings.len(), "warning", "warnings"));
    }
    let hue = match (problems.is_empty(), warnings.is_empty()) {
        (false, _) => t.unpaid,
        (true, false) => t.warranty,
        (true, true) => t.active,
    };
    let verdict = if parts.is_empty() {
        "no problems".to_string()
    } else {
        parts.join(" \u{b7} ")
    };
    let mut lines = vec![result(hue, vec![Span::styled(verdict, t.text())], look)];
    for (title, items) in [
        ("Problems", &problems),
        ("Warnings", &warnings),
        ("Fixed", &fixed),
    ] {
        if items.is_empty() {
            continue;
        }
        heading(&mut lines, title, Some(items.len()), look);
        let inner = look.width.saturating_sub(TREE);
        lines.extend(tree(by_scope(items, inner, look), look));
    }
    let rest: serde_json::Map<String, Value> = data
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(k, _)| !["problems", "warnings", "fixed"].contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let extra = generic::render(&Value::Object(rest), look);
    if !extra.is_empty() {
        lines.push(Line::default());
        lines.extend(extra);
    }
    lines
}

// Each scope once, its messages as a tree under it. Messages carry paths JC
// copies, so they wrap at spaces only and are never cut.
fn by_scope(items: &[Value], width: usize, look: &Look) -> Vec<Line<'static>> {
    let t = &look.theme;
    let mut lines = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let scope = str_of(&items[i], "scope");
        let room = match scope {
            Some(_) => width.saturating_sub(TREE),
            None => width,
        };
        let mut messages = Vec::new();
        while i < items.len() && str_of(&items[i], "scope") == scope {
            let message = match &items[i] {
                Value::String(s) => s.clone(),
                p => str_of(p, "message").unwrap_or("").to_string(),
            };
            for (k, row) in at_spaces(&text::flatten(&message), room)
                .into_iter()
                .enumerate()
            {
                // Continuation rows hang 2 cells in, so each message reads as one.
                let hang = if k == 0 { "" } else { "  " };
                messages.push(Line::from(Span::styled(format!("{hang}{row}"), t.text())));
            }
            i += 1;
        }
        match scope {
            Some(s) => {
                lines.push(Line::from(Span::styled(s.to_string(), t.text())));
                lines.extend(tree(messages, look));
            }
            None => lines.extend(messages),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human::ansi;
    use crate::human::tests::coloured;
    use serde_json::json;

    fn plain(lines: Vec<Line<'static>>) -> String {
        ansi::to_string(&lines, false)
    }

    #[test]
    fn clean_is_one_green_result_line() {
        let clean = json!({ "problems": [], "warnings": [], "fixed": [] });
        assert_eq!(plain(doctor(&clean, &Look::plain(80))), "● no problems\n");
        let look = coloured(80);
        let lines = doctor(&clean, &look);
        assert_eq!(lines[0].spans[0].style.fg, Some(look.theme.active));
    }

    #[test]
    fn problems_group_by_scope_as_trees() {
        let dirty = json!({ "problems": [
            { "scope": "#40 sers", "message": "zip missing: /a.zip" },
            { "scope": "#40 sers", "message": "dir missing: /a" },
            { "scope": "baidupcs", "message": "not logged in" } ],
            "warnings": [ { "scope": "config", "message": "no uploader" } ], "fixed": [] });
        let out = plain(doctor(&dirty, &Look::plain(80)));
        assert_eq!(
            out,
            "● 3 problems · 1 warning\n\
             \n\
             Problems  3\n\
             └  #40 sers\n\
             \x20  └  zip missing: /a.zip\n\
             \x20     dir missing: /a\n\
             \x20  baidupcs\n\
             \x20  └  not logged in\n\
             \n\
             Warnings  1\n\
             └  config\n\
             \x20  └  no uploader\n"
        );
        let look = coloured(80);
        assert_eq!(
            doctor(&dirty, &look)[0].spans[0].style.fg,
            Some(look.theme.unpaid)
        );
    }

    #[test]
    fn long_messages_wrap_at_spaces_and_keep_paths_whole() {
        let path = "/home/jc/Documents/dev-tools/partjobs/pump-full-hydraulics/delivery/pump-full-hydraulics-v2.1.0.zip";
        let data = json!({ "problems": [
            { "scope": "#6 bllc", "message": format!("package pump-full-hydraulics-v2.1.0 zip missing: {path}") } ],
            "warnings": [], "fixed": [] });
        let out = plain(doctor(&data, &Look::plain(80)));
        assert_eq!(
            out,
            format!(
                "● 1 problem\n\nProblems  1\n└  #6 bllc\n   └  package pump-full-hydraulics-v2.1.0 zip missing:\n        {path}\n"
            )
        );
    }

    #[test]
    fn warnings_alone_are_amber_and_fixes_without_scope_are_listed() {
        let data = json!({ "problems": [], "warnings": [ { "scope": "a", "message": "b" } ],
                           "fixed": [ "removed stale lock" ] });
        let look = coloured(80);
        assert_eq!(
            doctor(&data, &look)[0].spans[0].style.fg,
            Some(look.theme.warranty)
        );
        let out = plain(doctor(&data, &Look::plain(80)));
        assert!(out.starts_with("● 1 warning\n"), "{out}");
        assert!(out.ends_with("Fixed  1\n└  removed stale lock\n"), "{out}");
    }
}
