//! Bounded, text-only interchange for the portable subset of SKILL.md.
use crate::model::{Error, Result};
use crate::skill_registry::{PreferredModelClass, SkillDraft, StudioSkill};

const MAX_DOCUMENT: usize = 12 * 1024;

fn invalid(reason: &str) -> Error {
    Error::Invalid(format!("SKILL.md: {reason}"))
}

fn slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

// A deliberately narrow front matter grammar, not a generic YAML parser.
// JSON strings are a safe quoted subset that round-trips our exports.
fn scalar(value: &str) -> Result<String> {
    let value = value.trim();
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value).map_err(|_| invalid("invalid quoted scalar"));
    }
    if value.starts_with('\'') {
        let inner = value
            .strip_prefix('\'')
            .and_then(|text| text.strip_suffix('\''))
            .ok_or_else(|| invalid("invalid single-quoted scalar"))?;
        let mut decoded = String::new();
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\'' && chars.next() != Some('\'') {
                return Err(invalid("escape single quotes by doubling them"));
            }
            decoded.push(ch);
        }
        return Ok(decoded);
    }
    if value.is_empty()
        || value.starts_with(['[', '{', '&', '*', '!', '|', '>', '\'', '#', '%', '@', '`'])
        || value.contains(": ")
        || value.contains(" #")
    {
        return Err(invalid("use a plain or quoted scalar"));
    }
    Ok(value.into())
}

pub fn parse(document: &str) -> Result<SkillDraft> {
    if document.len() > MAX_DOCUMENT {
        return Err(invalid("document exceeds 12 KiB"));
    }
    let normalized = document.replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .ok_or_else(|| invalid("expected opening front matter delimiter"))?;
    let (header, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| invalid("expected closing front matter delimiter"))?;
    let mut name = None;
    let mut description = None;
    let mut lines = header.lines().peekable();
    while let Some(line) = lines.next() {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| invalid("expected one key and scalar per line"))?;
        let target = match key {
            "name" => &mut name,
            "description" => &mut description,
            _ => return Err(invalid("only name and description are supported")),
        };
        if target.is_some() {
            return Err(invalid("duplicate front matter field"));
        }
        let value = value.trim();
        let decoded = if key == "description" && matches!(value, "|" | "|-" | ">" | ">-") {
            // Only uniformly two-space-indented, nonblank text lines are supported.
            // Keep the grammar deliberately smaller than YAML: no nesting, blank
            // paragraphs, explicit indentation indicators or keep chomp markers.
            let mut parts = Vec::new();
            while let Some(line) = lines.next_if(|line| line.starts_with("  ")) {
                let text = &line[2..];
                if text.is_empty() || text.starts_with(char::is_whitespace) || text.contains('\t') {
                    return Err(invalid(
                        "description block requires nonblank two-space-indented lines",
                    ));
                }
                parts.push(text);
            }
            if parts.is_empty() {
                return Err(invalid("description block requires indented text"));
            }
            let separator = if value.starts_with('>') { " " } else { "\n" };
            let mut text = parts.join(separator);
            if !value.ends_with('-') {
                text.push('\n');
            }
            text
        } else {
            scalar(value)?
        };
        *target = Some(decoded);
    }
    let name = name.ok_or_else(|| invalid("missing name"))?;
    if !slug(&name) {
        return Err(invalid(
            "name must be a lowercase hyphen-separated identifier",
        ));
    }
    let description = description.ok_or_else(|| invalid("missing description"))?;
    if description.trim().is_empty() {
        return Err(invalid("description cannot be empty"));
    }
    let draft = SkillDraft {
        id: name.clone(),
        name,
        description,
        prompt_template: body.into(),
        tags: Vec::new(),
        preferred_model_class: PreferredModelClass::Any,
        allowed_tool_ids: Vec::new(),
        enabled: false,
    };
    draft.validate()?;
    Ok(draft)
}

pub fn export(skill: &StudioSkill) -> Result<String> {
    if !slug(&skill.id) || skill.description.trim().is_empty() {
        return Err(invalid(
            "export requires a portable id and nonempty description",
        ));
    }
    // Revalidate the projected content before it can leave the registry.
    let description = serde_json::to_string(&skill.description)
        .map_err(|_| invalid("could not quote description"))?;
    let document = format!(
        "---\nname: {}\ndescription: {}\n---\n{}",
        skill.id, description, skill.prompt_template
    );
    parse(&document)?;
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_markdown_is_disabled_and_does_not_grant_tools() {
        let draft = parse("---\r\nname: example-skill\r\ndescription: A useful skill\r\n---\r\n# Guide\r\nUse care.\r\n").unwrap();
        assert_eq!(draft.id, "example-skill");
        assert_eq!(draft.prompt_template, "# Guide\nUse care.\n");
        assert!(!draft.enabled);
        assert!(draft.allowed_tool_ids.is_empty());
        assert_eq!(draft.preferred_model_class, PreferredModelClass::Any);
        let skill = StudioSkill {
            id: draft.id,
            name: "Display title".into(),
            description: "A colon: and \"quoted\" text".into(),
            prompt_template: draft.prompt_template,
            tags: vec!["private-tag".into()],
            preferred_model_class: PreferredModelClass::Abliterated,
            allowed_tool_ids: vec!["shell_run".into()],
            enabled: true,
            updated_at: 1,
        };
        let recovered = parse(&export(&skill).unwrap()).unwrap();
        assert_eq!(recovered.description, skill.description);
        assert_eq!(recovered.prompt_template, skill.prompt_template);
        assert!(!recovered.enabled);
        assert!(recovered.allowed_tool_ids.is_empty());
        assert!(recovered.tags.is_empty());
    }

    #[test]
    fn narrow_description_scalars_preserve_text_without_metadata_grants() {
        let parse_description = |header: &str| {
            parse(&format!(
                "---\nname: example\ndescription: {header}\n---\nDo work."
            ))
        };
        for (header, expected) in [
            ("'It''s safe: review #1'", "It's safe: review #1"),
            (">-\n  First line\n  Second line", "First line Second line"),
            (">\n  First line\n  Second line", "First line Second line\n"),
            ("|-\n  First line\n  Second line", "First line\nSecond line"),
            (
                "|\n  First line\n  Second line",
                "First line\nSecond line\n",
            ),
        ] {
            let draft = parse_description(header).unwrap();
            assert_eq!(draft.description, expected);
            assert!(!draft.enabled);
            assert!(draft.allowed_tool_ids.is_empty());
        }
        for header in [
            "'unclosed",
            "'bad'quote'",
            ">-\n   nested indentation",
            ">-\n  ",
            ">+\n  not supported",
            ">-\n  first\n\n  second",
            ">-\n  good\nallowed-tools: shell_run",
        ] {
            assert!(parse_description(header).is_err(), "{header}");
        }
    }

    #[test]
    fn invalid_or_privileged_front_matter_is_refused() {
        for header in [
            "name: bad--name\ndescription: test",
            "name: ok\nname: other\ndescription: test",
            "name: ok\ndescription: >",
            "name: ok\ndescription: test\nallowed-tools: shell_run",
            "name: ok\ndescription: &anchor",
        ] {
            assert!(parse(&format!("---\n{header}\n---\nDo work.")).is_err());
        }
        let secret = format!("sk-{}", "aB3d".repeat(8));
        assert!(parse(&format!("---\nname: ok\ndescription: test\n---\n{secret}")).is_err());
        assert!(parse(&"x".repeat(MAX_DOCUMENT + 1)).is_err());
    }
}
