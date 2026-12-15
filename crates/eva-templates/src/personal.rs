//! The app writes a narrow subset of standard template TOML. Copies keep the
//! original setup checks, action, questions and defaults, never filled answers.

use crate::{
    extract_placeholders, parse_and_validate, Template, TemplateBlank, TemplateKind, TemplateLevel,
    TemplateNeeds,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateDraft {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub kind: TemplateKind,
    pub prompt: String,
    pub copy_from: Option<String>,
    pub revision: Option<String>,
}

impl TemplateDraft {
    pub fn prepare(&self, id: &str, original: Option<&Template>) -> Result<Template, &'static str> {
        let title = self.title.trim();
        let summary = self.summary.trim();
        if title.is_empty() || title.chars().count() > 100 || title.contains(char::is_control) {
            return Err("Give the template a name of up to 100 characters on one line.");
        }
        if summary.chars().count() > 240 || summary.contains(char::is_control) {
            return Err("Keep the description to one line of up to 240 characters.");
        }
        if self.prompt.trim().is_empty()
            || self.prompt.len() > 16 * 1024
            || self.prompt.contains('\0')
        {
            return Err("Enter a prompt of up to 16 KB.");
        }
        if original.is_some_and(|t| t.kind != self.kind) {
            return Err("Start a new template to choose a different category.");
        }
        // Limit expansion for a repeatedly referenced input.
        if self.prompt.matches('{').count() > 64 {
            return Err("Use at most 64 opening braces in the prompt.");
        }
        let fields = extract_placeholders(&self.prompt);
        if fields.len() > 16 || fields.iter().any(|name| name.len() > 64) {
            return Err("Use up to 16 questions with names of at most 64 characters.");
        }
        let mut blanks: Vec<TemplateBlank> = original
            .into_iter()
            .flat_map(|t| &t.blanks)
            .filter(|b| fields.contains(&b.name))
            .cloned()
            .collect();
        for name in fields {
            if blanks.iter().any(|b| b.name == name) {
                continue;
            }
            let mut question = name.replace(['_', '-'], " ");
            if question.trim().is_empty() {
                return Err("Give each question a name with at least one letter or number.");
            }
            question[..1].make_ascii_uppercase();
            blanks.push(TemplateBlank {
                name,
                question,
                default: None,
            });
        }
        let level = match self.kind {
            TemplateKind::Chat => TemplateLevel::Chat,
            TemplateKind::Work => TemplateLevel::Work,
            TemplateKind::Factory => TemplateLevel::Build,
        };
        let factory = self.kind == TemplateKind::Factory;
        let t = Template {
            id: id.into(),
            title: title.into(),
            description: if summary.is_empty() { title } else { summary }.into(),
            kind: self.kind,
            level: original.map_or(level, |t| t.level),
            action: original.and_then(|t| t.action),
            needs: original.map_or_else(
                || TemplateNeeds {
                    code_folder: factory,
                    factory,
                    ..Default::default()
                },
                |t| t.needs.clone(),
            ),
            words: self.prompt.clone(),
            blanks,
        };
        let raw = personal_toml(&t)?;
        if raw.len() > 48 * 1024 {
            return Err("Shorten the prompt or use fewer default answers.");
        }
        parse_and_validate(&raw).map_err(|_| "Check the template name, prompt and questions.")
    }
}

/// A byte-for-byte match is required before replacing or removing a file.
/// Files maintained by hand remain available for use and duplication.
pub fn personal_toml(template: &Template) -> Result<String, &'static str> {
    let text = toml::to_string_pretty(template).map_err(|_| "Could not format the template.")?;
    Ok(format!("# Personal template saved by Eva.\n{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bundled_templates, fill_template};

    fn draft(prompt: &str) -> TemplateDraft {
        TemplateDraft {
            title: "My handoff".into(),
            summary: String::new(),
            kind: TemplateKind::Chat,
            prompt: prompt.into(),
            copy_from: None,
            revision: None,
        }
    }

    #[test]
    fn personal_draft_round_trips_with_questions_and_literal_braces() {
        let input = draft("Use {first_note} twice\n{first_note} and {{extra}}.");
        let template = input.prepare("my-test", None).unwrap();
        assert_eq!(template.blanks.len(), 1);
        assert_eq!(template.blanks[0].question, "First note");
        assert_eq!(template.words, input.prompt);
        let answers = [("first_note".into(), "Café {text}".into())].into();
        assert_eq!(
            fill_template(&template, &answers).unwrap().words,
            "Use Café {text} twice\nCafé {text} and {extra}."
        );
        assert!(draft(" \t").prepare("my-test", None).is_err());
        assert!(draft(&"{a}".repeat(65)).prepare("my-test", None).is_err());
    }

    #[test]
    fn preview_bounds_repeated_answers_before_expanding_them() {
        let t = draft(&"{a}".repeat(64)).prepare("my-test", None).unwrap();
        let mut values = [("a".into(), "x".repeat(32 * 1024))].into();
        assert_eq!(
            crate::fill_preview(&t, &values).unwrap().words.len(),
            2 * 1024 * 1024
        );
        values.get_mut("a").unwrap().push('x');
        assert_eq!(
            crate::fill_preview(&t, &values),
            Err(crate::TemplateError::PreviewTooLarge)
        );
    }

    #[test]
    fn copied_templates_keep_their_action_inputs_and_preconditions() {
        for t in bundled_templates() {
            let mut copy = draft(&t.words);
            copy.kind = t.kind;
            let edited = copy.prepare("my-test", Some(&t)).unwrap();
            assert_eq!(edited.needs, t.needs);
            assert_eq!(edited.action, t.action);
            assert_eq!(edited.blanks, t.blanks);
            assert_eq!(edited.level, t.level);
        }
    }
}
