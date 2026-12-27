//! Template gallery subcommands (`eva templates [list|show|use|check]`).

use std::collections::BTreeMap;
use std::env;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitCode, Stdio};

use clap::{Subcommand, ValueEnum};
use eva_factory::FactoryStore;
use eva_packs::load_registry as load_packs_registry;
use eva_plugins::{HostVault, PluginStore, UnavailableVault};
use eva_templates::{
    check_file, evaluate_needs, fill_template, get_template, list_template_entries, next_command,
    CheckResult, EnvironmentCheck, FilledTemplate, NeedStatus, Template, TemplateAction,
    TemplateKind, TemplateLevel, TemplateListing, TemplateSource,
};
use serde::Serialize;

use crate::packs_cmd;
use crate::{emit_error, eva_data_dir, out_line, print_json, Style};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum KindArg {
    Chat,
    Work,
    Factory,
}

impl From<KindArg> for TemplateKind {
    fn from(value: KindArg) -> Self {
        match value {
            KindArg::Chat => Self::Chat,
            KindArg::Work => Self::Work,
            KindArg::Factory => Self::Factory,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum LevelArg {
    Chat,
    Work,
    Build,
}

impl From<LevelArg> for TemplateLevel {
    fn from(value: LevelArg) -> Self {
        match value {
            LevelArg::Chat => Self::Chat,
            LevelArg::Work => Self::Work,
            LevelArg::Build => Self::Build,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum TemplatesAction {
    /// List available templates, grouped by kind.
    List {
        /// Filter by kind (chat, work, or factory).
        #[arg(long, value_enum)]
        kind: Option<KindArg>,

        /// Filter by level (chat, work, or build).
        #[arg(long, value_enum)]
        level: Option<LevelArg>,
    },

    /// Show full details of one template, including its blanks and needs.
    Show {
        /// Template identifier.
        id: String,
    },

    /// Fill a template's blanks and start chat or print the next command.
    Use {
        /// Template identifier.
        id: String,

        /// Set a blank value as name=value (may be repeated).
        #[arg(long = "set", value_name = "NAME=VALUE")]
        sets: Vec<String>,

        /// Only print the filled words.
        #[arg(long)]
        print: bool,
    },

    /// Check whether a template TOML file is valid and report the line of the first mistake.
    Check {
        /// Path to the template TOML file.
        file: PathBuf,
    },
}

struct CliEnvCheck {
    data_dir: PathBuf,
    cwd: PathBuf,
    has_paid_lane: bool,
}

impl CliEnvCheck {
    fn load(data_dir: PathBuf) -> Result<Self, String> {
        let has_paid_lane = packs_cmd::has_paid_lane_configured(&data_dir)?;
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Ok(Self {
            data_dir,
            cwd,
            has_paid_lane,
        })
    }
}

fn looks_like_code_folder(dir: &Path) -> bool {
    const MARKERS: &[&str] = &[
        ".git",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "Makefile",
    ];
    MARKERS.iter().any(|marker| dir.join(marker).exists())
}

impl EnvironmentCheck for CliEnvCheck {
    fn is_pack_ready(&self, pack_id: &str) -> bool {
        load_packs_registry(&self.data_dir)
            .ok()
            .and_then(|reg| reg.packs.get(pack_id).map(|rec| rec.complete))
            .unwrap_or(false)
    }

    fn is_plugin_on(&self, plugin_id: &str) -> bool {
        if let Ok(store) = PluginStore::with_default_catalog(&self.data_dir, HostVault::open(&self.data_dir)) {
            if let Ok(accounts) = store.list_accounts(None) {
                return accounts
                    .iter()
                    .any(|acc| acc.service == plugin_id && acc.ready);
            }
        }
        if let Ok(store) = PluginStore::with_default_catalog(&self.data_dir, UnavailableVault) {
            if let Ok(accounts) = store.list_accounts(None) {
                return accounts
                    .iter()
                    .any(|acc| acc.service == plugin_id && acc.ready);
            }
        }
        false
    }

    fn has_code_folder(&self) -> bool {
        looks_like_code_folder(&self.cwd)
    }

    fn factory_names(&self) -> Vec<String> {
        FactoryStore::new(&self.data_dir)
            .list_names()
            .unwrap_or_default()
    }

    fn has_tool_model(&self) -> bool {
        if self.has_paid_lane {
            return true;
        }
        self.is_pack_ready("paid-chat")
            || self.is_pack_ready("private-chat")
            || self.is_pack_ready("coding-helper")
    }
}

#[derive(Serialize)]
struct TemplatesListOutput {
    templates: Vec<TemplateListing>,
}

#[derive(Serialize)]
struct TemplateShowOutput {
    template: Template,
    source: TemplateSource,
    overrides_built_in: bool,
    needs_status: Vec<NeedStatus>,
    ready: bool,
}

#[derive(Serialize)]
struct TemplateUseOutput {
    filled: FilledTemplate,
    next_command: String,
    needs_status: Vec<NeedStatus>,
    missing_needs: Vec<NeedStatus>,
    ready: bool,
    print_only: bool,
}

#[derive(Serialize)]
struct TemplateCheckOutput {
    file: String,
    #[serde(flatten)]
    result: CheckResult,
}

pub(crate) fn run_templates(
    action: Option<TemplatesAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        None => run_list(None, None, json, style),
        Some(TemplatesAction::List { kind, level }) => run_list(
            kind.map(TemplateKind::from),
            level.map(TemplateLevel::from),
            json,
            style,
        ),
        Some(TemplatesAction::Show { id }) => run_show(&id, json, style),
        Some(TemplatesAction::Use { id, sets, print }) => run_use(&id, &sets, print, json, style),
        Some(TemplatesAction::Check { file }) => run_check(&file, json, style),
    }
}

fn run_list(
    kind: Option<TemplateKind>,
    level: Option<TemplateLevel>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let data_dir = eva_data_dir();
    let env_check = match CliEnvCheck::load(data_dir.clone()) {
        Ok(check) => check,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let (listings, warnings) = list_template_entries(Some(&data_dir), &env_check, kind, level);

    if json {
        return print_json(&TemplatesListOutput {
            templates: listings,
        });
    }

    for warn in &warnings {
        let loc = warn
            .line
            .map(|l| format!(" (line {l})"))
            .unwrap_or_default();
        let _ = writeln!(
            io::stderr(),
            "Skipping broken template {}{}: {} (run `eva templates check {}`)",
            warn.path.display(),
            loc,
            warn.message,
            warn.path.display()
        );
    }

    if listings.is_empty() {
        out_line("No templates match that filter.")?;
        return Ok(ExitCode::SUCCESS);
    }

    let id_w = listings
        .iter()
        .map(|item| item.template.id.len())
        .max()
        .unwrap_or(0);

    let mut first_group = true;
    for group_kind in TemplateKind::all() {
        let group: Vec<&TemplateListing> = listings
            .iter()
            .filter(|item| item.template.kind == group_kind)
            .collect();
        if group.is_empty() {
            continue;
        }
        if !first_group {
            out_line("")?;
        }
        first_group = false;

        out_line(group_kind.heading())?;
        for item in group {
            let source_tag = match item.source {
                TemplateSource::BuiltIn => "",
                TemplateSource::User => " [custom]",
                TemplateSource::UserOverridesBuiltIn => " [custom, replaces built-in]",
            };
            let status_tag = if item.ready {
                String::new()
            } else {
                format!(" {}", style.yellow("[needs setup]"))
            };
            out_line(&format!(
                "  {:<id_w$}  {}{} — {}{}",
                item.template.id,
                item.template.title,
                source_tag,
                item.template.description,
                status_tag
            ))?;

            if !item.needs_status.is_empty() {
                let unmet: Vec<&NeedStatus> =
                    item.needs_status.iter().filter(|n| !n.met).collect();
                if unmet.is_empty() {
                    let labels: Vec<&str> = item
                        .needs_status
                        .iter()
                        .map(|n| n.label.as_str())
                        .collect();
                    out_line(&format!(
                        "  {:<id_w$}  needs: {} (ready)",
                        "",
                        labels.join(", ")
                    ))?;
                } else {
                    for need in unmet {
                        out_line(&format!(
                            "  {:<id_w$}  needs {}: {}",
                            "", need.label, need.fix_command
                        ))?;
                    }
                }
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn run_show(id: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    let data_dir = eva_data_dir();
    let env_check = match CliEnvCheck::load(data_dir.clone()) {
        Ok(check) => check,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let Some(loaded) = get_template(Some(&data_dir), id) else {
        return emit_error(
            &format!(
                "No template with id '{id}'. Run `eva templates list` to see available templates."
            ),
            json,
            1,
        );
    };

    let needs_status = evaluate_needs(&loaded.template.needs, &env_check);
    let ready = needs_status.iter().all(|n| n.met);
    let overrides_built_in = loaded.source.overrides_built_in();

    if json {
        return print_json(&TemplateShowOutput {
            template: loaded.template,
            source: loaded.source,
            overrides_built_in,
            needs_status,
            ready,
        });
    }

    let tpl = &loaded.template;
    out_line(&format!("{} ({})", tpl.title, tpl.id))?;
    out_line(&tpl.description)?;
    out_line(&format!(
        "Kind: {}  Level: {}  Source: {}",
        tpl.kind,
        tpl.level,
        loaded.source.label()
    ))?;

    out_line("")?;
    out_line("Needs")?;
    if needs_status.is_empty() {
        out_line("  Nothing extra needed.")?;
    } else {
        for need in &needs_status {
            if need.met {
                out_line(&format!("  {} {}", style.green("[ready]"), need.label))?;
            } else {
                out_line(&format!(
                    "  {} {} — set it up with `{}`",
                    style.yellow("[missing]"),
                    need.label,
                    need.fix_command
                ))?;
            }
        }
    }

    out_line("")?;
    out_line("Blanks")?;
    if tpl.blanks.is_empty() {
        out_line("  None.")?;
    } else {
        for blank in &tpl.blanks {
            match &blank.default {
                Some(def) => out_line(&format!(
                    "  {} — {} (default: {})",
                    blank.name, blank.question, def
                ))?,
                None => out_line(&format!("  {} — {}", blank.name, blank.question))?,
            }
        }
    }

    out_line("")?;
    out_line("Words")?;
    out_line(tpl.words.trim())?;

    Ok(ExitCode::SUCCESS)
}

fn parse_set_args(sets: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for raw in sets {
        let Some((k, v)) = raw.split_once('=') else {
            return Err(format!(
                "Invalid --set value '{raw}'. Use the form name=value."
            ));
        };
        let key = k.trim();
        if key.is_empty() {
            return Err(format!(
                "Invalid --set value '{raw}'. Blank name before '=' cannot be empty."
            ));
        }
        map.insert(key.to_string(), v.to_string());
    }
    Ok(map)
}

fn prompt_missing_blanks(
    template: &Template,
    provided: &mut BTreeMap<String, String>,
    json: bool,
) -> Result<(), String> {
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal() && !json;
    let stdin = io::stdin();
    let mut reader = stdin.lock();

    for blank in &template.blanks {
        if provided.contains_key(&blank.name) {
            continue;
        }
        if interactive {
            let mut err = io::stderr().lock();
            match &blank.default {
                Some(def) => {
                    let _ = write!(err, "{} [{}]: ", blank.question, def);
                }
                None => {
                    let _ = write!(err, "{}: ", blank.question);
                }
            }
            let _ = err.flush();
        }

        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| format!("Could not read answer for '{}': {err}", blank.name))?;

        if bytes == 0 {
            if let Some(def) = &blank.default {
                provided.insert(blank.name.clone(), def.clone());
                continue;
            }
            return Err(format!(
                "Missing value for blank '{}'. Pass --set {}=<value>.",
                blank.name, blank.name
            ));
        }

        let answer = line.trim();
        if answer.is_empty() {
            if let Some(def) = &blank.default {
                provided.insert(blank.name.clone(), def.clone());
            } else {
                return Err(format!(
                    "Blank '{}' requires a value. Pass --set {}=<value>.",
                    blank.name, blank.name
                ));
            }
        } else {
            provided.insert(blank.name.clone(), answer.to_string());
        }
    }

    Ok(())
}

fn run_use(
    id: &str,
    sets: &[String],
    print_only: bool,
    json: bool,
    _style: &Style,
) -> io::Result<ExitCode> {
    let data_dir = eva_data_dir();
    let env_check = match CliEnvCheck::load(data_dir.clone()) {
        Ok(check) => check,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let Some(loaded) = get_template(Some(&data_dir), id) else {
        return emit_error(
            &format!(
                "No template with id '{id}'. Run `eva templates list` to see available templates."
            ),
            json,
            1,
        );
    };

    let mut provided = match parse_set_args(sets) {
        Ok(map) => map,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    if let Err(msg) = prompt_missing_blanks(&loaded.template, &mut provided, json) {
        return emit_error(&msg, json, 1);
    }

    let filled = match fill_template(&loaded.template, &provided) {
        Ok(f) => f,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let needs_status = evaluate_needs(&loaded.template.needs, &env_check);
    let missing_needs: Vec<NeedStatus> = needs_status
        .iter()
        .filter(|n| !n.met)
        .cloned()
        .collect();
    let ready = missing_needs.is_empty();
    let cmd_line = next_command(&filled, &env_check);

    if json {
        return print_json(&TemplateUseOutput {
            filled,
            next_command: cmd_line,
            needs_status,
            missing_needs,
            ready,
            print_only,
        });
    }

    if print_only {
        out_line(filled.words.trim())?;
        return Ok(ExitCode::SUCCESS);
    }

    if filled.action == TemplateAction::Chat {
        return start_chat_with_words(&filled.words);
    }

    out_line(&cmd_line)?;
    for missing in &missing_needs {
        out_line(&format!("Note: {}.", missing.missing_message))?;
    }

    Ok(ExitCode::SUCCESS)
}

fn start_chat_with_words(words: &str) -> io::Result<ExitCode> {
    let exe = env::current_exe()?;
    let single_line = words
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let mut child = eva_router::with_own_keys(&mut ProcessCommand::new(exe))
        .arg("chat")
        .stdin(Stdio::piped())
        .spawn()?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{single_line}");
    }

    let status = child.wait()?;
    let code = status
        .code()
        .and_then(|c| u8::try_from(c).ok())
        .unwrap_or(1);
    Ok(ExitCode::from(code))
}

fn run_check(file: &Path, json: bool, _style: &Style) -> io::Result<ExitCode> {
    let result = match check_file(file) {
        Ok(res) => res,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        let code = if result.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
        let _ = print_json(&TemplateCheckOutput {
            file: file.display().to_string(),
            result,
        })?;
        return Ok(code);
    }

    if result.ok {
        let id = result.template_id.as_deref().unwrap_or("template");
        out_line(&format!("OK: '{}' ({}) is valid.", id, file.display()))?;
        Ok(ExitCode::SUCCESS)
    } else if let Some(issue) = result.issue {
        out_line(&format!(
            "Invalid template at {}, line {}: {}",
            file.display(),
            issue.line,
            issue.message
        ))?;
        Ok(ExitCode::from(1))
    } else {
        out_line(&format!("Invalid template at {}.", file.display()))?;
        Ok(ExitCode::from(1))
    }
}
