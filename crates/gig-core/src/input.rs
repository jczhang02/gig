// The input rules of the services, one function per input. A service runs
// them on its arguments and the dashboard's forms run them on a field as
// it is left, so both refuse a value in the same words and name the same
// `Field`; a rule changed here changes for both.

use crate::{clock, Error, Field, Result};
use std::fmt::Display;

// Slugs name directories and object keys, so they stay plain lowercase ASCII.
pub fn slug(slug: &str) -> Result<()> {
    let ok = !slug.is_empty()
        && slug.len() <= 64
        && slug
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && slug.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
        && !slug.contains("..");
    if ok {
        return Ok(());
    }
    Err(Error::InvalidInput(format!(
        "invalid slug {slug:?}: 1-64 lowercase ASCII letters, digits, '-', '_' or '.', starting with a letter or digit"
    ))
    .at(Field::Slug))
}

// Whether an order or a draft holds the slug is the caller's lookup: the
// database for a service, the dashboard's snapshot for a form.
pub fn order_slug_free(slug: &str, held: bool) -> Result<()> {
    if !held {
        return Ok(());
    }
    Err(Error::InvalidInput(format!("order slug {slug} already exists")).at(Field::Slug))
}

pub fn draft_slug_free(slug: &str, held: bool) -> Result<()> {
    if !held {
        return Ok(());
    }
    Err(Error::InvalidInput(format!("draft slug {slug} already exists")).at(Field::Slug))
}

// Promoting a draft registers an order under the draft's slug.
pub fn draft_slug_clear_of_orders(slug: &str, held_by_order: bool) -> Result<()> {
    if !held_by_order {
        return Ok(());
    }
    Err(Error::InvalidInput(format!("an order named {slug} already exists")).at(Field::Slug))
}

pub fn title(title: &str) -> Result<()> {
    filled(Field::Title, title)
}

// The first type is the order's; each further one adds its own AGENTS.md
// sections, so naming one twice adds nothing.
pub fn project_types<T: PartialEq + Display>(types: &[T]) -> Result<(&T, &[T])> {
    let Some((first, rest)) = types.split_first() else {
        return Err(Error::InvalidInput("no project type given".into()).at(Field::ProjectType));
    };
    let twice = types
        .iter()
        .enumerate()
        .find(|(i, t)| types[..*i].contains(t));
    if let Some((_, t)) = twice {
        return Err(
            Error::InvalidInput(format!("project type {t} is given twice")).at(Field::ProjectType),
        );
    }
    Ok((first, rest))
}

pub fn price(minor: i64) -> Result<()> {
    not_negative(Field::Price, minor)
}

pub fn amount(minor: i64) -> Result<()> {
    not_negative(Field::Amount, minor)
}

pub fn date(text: &str) -> Result<()> {
    clock::parse_date(text).map_err(|e| e.at(Field::Date))?;
    Ok(())
}

pub fn reason(text: &str) -> Result<()> {
    filled(Field::Reason, text)
}

pub fn description(text: &str) -> Result<()> {
    filled(Field::Description, text)
}

pub fn note(text: &str) -> Result<()> {
    filled(Field::Note, text)
}

pub fn score(score: i64) -> Result<()> {
    if (1..=5).contains(&score) {
        return Ok(());
    }
    Err(Error::InvalidInput("score must be 1..5".into()).at(Field::Score))
}

// The scorecard's counts: decisions, repeat questions, cleanups, report
// reworks.
pub fn count(field: Field, n: i64) -> Result<()> {
    not_negative(field, n)
}

fn filled(field: Field, text: &str) -> Result<()> {
    if !text.trim().is_empty() {
        return Ok(());
    }
    Err(Error::InvalidInput(format!("{} is empty", field.name())).at(field))
}

fn not_negative(field: Field, n: i64) -> Result<()> {
    if n >= 0 {
        return Ok(());
    }
    Err(Error::InvalidInput(format!("{} must not be negative", field.name())).at(field))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProjectType;

    // What the CLI prints and the dashboard shows under the field.
    fn refused(r: Result<()>) -> (String, Option<Field>) {
        let e = r.unwrap_err();
        assert_eq!(e.code(), "invalid_input");
        (e.to_string(), e.field())
    }

    #[test]
    fn slugs() {
        slug("tk-dtf-compact").unwrap();
        slug("a1.b_c").unwrap();
        for bad in ["", "Abc", "-a", "a b", "a/b", "中文", "a..b"] {
            let (shown, field) = refused(slug(bad));
            assert!(shown.starts_with("invalid input: invalid slug"), "{bad}");
            assert_eq!(field, Some(Field::Slug));
        }
    }

    #[test]
    fn a_held_slug_is_refused_in_the_words_of_its_holder() {
        order_slug_free("a", false).unwrap();
        draft_slug_free("a", false).unwrap();
        draft_slug_clear_of_orders("a", false).unwrap();
        let slug = Some(Field::Slug);
        assert_eq!(
            refused(order_slug_free("a", true)),
            ("invalid input: order slug a already exists".into(), slug)
        );
        assert_eq!(
            refused(draft_slug_free("a", true)),
            ("invalid input: draft slug a already exists".into(), slug)
        );
        assert_eq!(
            refused(draft_slug_clear_of_orders("a", true)),
            (
                "invalid input: an order named a already exists".into(),
                slug
            )
        );
    }

    #[test]
    fn texts_a_service_needs_are_not_blank() {
        for (rule, field, name) in [
            (title as fn(&str) -> Result<()>, Field::Title, "title"),
            (reason, Field::Reason, "reason"),
            (description, Field::Description, "description"),
            (note, Field::Note, "note"),
        ] {
            rule("x").unwrap();
            assert_eq!(
                refused(rule(" \n ")),
                (format!("invalid input: {name} is empty"), Some(field))
            );
        }
    }

    #[test]
    fn money_and_counts_are_not_negative() {
        for (rule, field, name) in [
            (price as fn(i64) -> Result<()>, Field::Price, "price"),
            (amount, Field::Amount, "amount"),
        ] {
            rule(0).unwrap();
            assert_eq!(
                refused(rule(-1)),
                (
                    format!("invalid input: {name} must not be negative"),
                    Some(field)
                )
            );
        }
        for (field, name) in [
            (Field::Decisions, "decisions"),
            (Field::RepeatQuestions, "repeat_questions"),
            (Field::Cleanups, "cleanups"),
            (Field::ReportReworks, "report_reworks"),
        ] {
            count(field, 0).unwrap();
            assert_eq!(
                refused(count(field, -1)),
                (
                    format!("invalid input: {name} must not be negative"),
                    Some(field)
                )
            );
        }
    }

    #[test]
    fn a_score_is_one_to_five() {
        for s in 1..=5 {
            score(s).unwrap();
        }
        for s in [0, 6] {
            assert_eq!(
                refused(score(s)),
                (
                    "invalid input: score must be 1..5".into(),
                    Some(Field::Score)
                )
            );
        }
    }

    #[test]
    fn a_date_is_gig_cores_date() {
        date("2026-09-29").unwrap();
        let (shown, field) = refused(date("2026-13-45"));
        assert!(
            shown.starts_with("invalid input: invalid date \"2026-13-45\""),
            "{shown}"
        );
        assert_eq!(field, Some(Field::Date));
    }

    #[test]
    fn project_types_name_the_first_and_none_twice() {
        let (first, rest) = project_types(&[ProjectType::Tool, ProjectType::CvMl]).unwrap();
        assert_eq!(
            (*first, rest),
            (ProjectType::Tool, &[ProjectType::CvMl][..])
        );
        let none: [ProjectType; 0] = [];
        let e = project_types(&none).unwrap_err();
        assert_eq!(
            (e.to_string(), e.field()),
            (
                "invalid input: no project type given".into(),
                Some(Field::ProjectType)
            )
        );
        let e = project_types(&["tool", "cv_ml", "tool"]).unwrap_err();
        assert_eq!(
            (e.to_string(), e.field()),
            (
                "invalid input: project type tool is given twice".into(),
                Some(Field::ProjectType)
            )
        );
    }
}
