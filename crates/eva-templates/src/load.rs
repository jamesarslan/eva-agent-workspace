use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::check::parse_and_validate;
use crate::needs::{evaluate_needs, EnvironmentCheck};
use crate::types::{
    LoadWarning, LoadedTemplate, Template, TemplateKind, TemplateLevel, TemplateListing,
    TemplateSource,
};

include!(concat!(env!("OUT_DIR"), "/bundled_templates.rs"));

/// Return the folder where a person's own templates live inside `eva_home`.
pub fn user_templates_dir(eva_home: &Path) -> PathBuf {
    eva_home.join("templates")
}

/// Return all built-in templates embedded in this crate.
pub fn bundled_templates() -> Vec<Template> {
    BUNDLED_TEMPLATES
        .iter()
        .map(|entry| {
            parse_and_validate(entry.raw_toml).unwrap_or_else(|issue| {
                panic!(
                    "built-in template {} failed validation at line {}: {}",
                    entry.file_name, issue.line, issue.message
                )
            })
        })
        .collect()
}

/// Load built-in templates and merge any valid user templates from `<eva_home>/templates/*.toml`.
///
/// User templates with the same `id` as a built-in replace it and are marked
/// `TemplateSource::UserOverridesBuiltIn`. Invalid user files are skipped and reported in warnings.
pub fn load_templates_with_warnings(
    eva_home: Option<&Path>,
) -> (Vec<LoadedTemplate>, Vec<LoadWarning>) {
    let mut by_id: BTreeMap<String, LoadedTemplate> = BTreeMap::new();
    let mut warnings = Vec::new();

    for template in bundled_templates() {
        let id = template.id.clone();
        by_id.insert(
            id,
            LoadedTemplate {
                template,
                source: TemplateSource::BuiltIn,
                path: None,
            },
        );
    }

    if let Some(home) = eva_home {
        let dir = user_templates_dir(home);
        if dir.is_dir() {
            let mut paths = Vec::new();
            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("toml") {
                        paths.push(path);
                    }
                }
            }
            paths.sort();

            for path in paths {
                let raw = match fs::read_to_string(&path) {
                    Ok(s) => s,
                    Err(err) => {
                        warnings.push(LoadWarning {
                            path,
                            line: None,
                            message: format!("Could not read file: {err}"),
                        });
                        continue;
                    }
                };
                match parse_and_validate(&raw) {
                    Ok(template) => {
                        let source = if by_id
                            .get(&template.id)
                            .is_some_and(|existing| existing.source == TemplateSource::BuiltIn)
                        {
                            TemplateSource::UserOverridesBuiltIn
                        } else if by_id
                            .get(&template.id)
                            .is_some_and(|existing| existing.source.overrides_built_in())
                        {
                            TemplateSource::UserOverridesBuiltIn
                        } else {
                            TemplateSource::User
                        };
                        by_id.insert(
                            template.id.clone(),
                            LoadedTemplate {
                                template,
                                source,
                                path: Some(path),
                            },
                        );
                    }
                    Err(issue) => {
                        warnings.push(LoadWarning {
                            path,
                            line: Some(issue.line),
                            message: issue.message,
                        });
                    }
                }
            }
        }
    }

    let mut list: Vec<LoadedTemplate> = by_id.into_values().collect();
    list.sort_by(|a, b| {
        a.template
            .kind
            .cmp(&b.template.kind)
            .then_with(|| a.template.id.cmp(&b.template.id))
    });
    (list, warnings)
}

/// List loaded templates, optionally filtered by `kind` and/or `level`.
pub fn list_templates(
    eva_home: Option<&Path>,
    kind: Option<TemplateKind>,
    level: Option<TemplateLevel>,
) -> Vec<LoadedTemplate> {
    let (all, _) = load_templates_with_warnings(eva_home);
    filter_templates(all, kind, level)
}

/// Filter an already-loaded template list by optional `kind` and `level`.
pub fn filter_templates(
    templates: Vec<LoadedTemplate>,
    kind: Option<TemplateKind>,
    level: Option<TemplateLevel>,
) -> Vec<LoadedTemplate> {
    templates
        .into_iter()
        .filter(|item| kind.is_none_or(|k| item.template.kind == k))
        .filter(|item| level.is_none_or(|l| item.template.level == l))
        .collect()
}

/// Build gallery listings with evaluated prerequisite status, suitable for CLI or web UI.
pub fn list_template_entries(
    eva_home: Option<&Path>,
    env: &dyn EnvironmentCheck,
    kind: Option<TemplateKind>,
    level: Option<TemplateLevel>,
) -> (Vec<TemplateListing>, Vec<LoadWarning>) {
    let (all, warnings) = load_templates_with_warnings(eva_home);
    let filtered = filter_templates(all, kind, level);
    let listings = filtered
        .into_iter()
        .map(|item| {
            let needs_status = evaluate_needs(&item.template.needs, env);
            let ready = needs_status.iter().all(|n| n.met);
            let overrides_built_in = item.source.overrides_built_in();
            TemplateListing {
                template: item.template,
                source: item.source,
                overrides_built_in,
                needs_status,
                ready,
            }
        })
        .collect();
    (listings, warnings)
}

/// Look up one template by `id`, with user templates taking precedence over built-ins.
pub fn get_template(eva_home: Option<&Path>, id: &str) -> Option<LoadedTemplate> {
    let (all, _) = load_templates_with_warnings(eva_home);
    all.into_iter().find(|item| item.template.id == id)
}
