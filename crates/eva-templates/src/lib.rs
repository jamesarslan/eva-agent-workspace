//! Template gallery: friendly chat starters, useful work recipes, and code factory jobs.
#![forbid(unsafe_code)]

pub mod check;
pub mod load;
pub mod needs;
pub mod personal;
pub mod render;
pub mod types;

pub use check::{check_file, check_str, parse_and_validate};
pub use load::{
    bundled_templates, filter_templates, get_template, list_template_entries, list_templates,
    load_templates_with_warnings, user_templates_dir,
};
pub use needs::{evaluate_needs, next_command, EnvironmentCheck};
pub use render::{extract_placeholders, fill_preview, fill_template};
pub use types::{
    CheckIssue, CheckResult, FilledTemplate, LoadWarning, LoadedTemplate, NeedKind, NeedStatus,
    Template, TemplateAction, TemplateBlank, TemplateError, TemplateKind, TemplateLevel,
    TemplateListing, TemplateNeeds, TemplateSource,
};
