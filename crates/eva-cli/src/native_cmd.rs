//! Native presets are shared with the service but also work without it.
use crate::{emit_error, eva_data_dir, out_line, print_json};
use eva_helpers::presets::{self, Change, Preset};
use std::io;
use std::process::ExitCode;

#[derive(Clone, Debug, clap::Subcommand)]
pub(crate) enum Action {
    /// Show saved presets and the active default.
    List,
    /// Save a new preset. Use lane IDs from eva lanes. Omit --worker to inherit the main model.
    Add {
        name: String,
        #[arg(long)]
        primary: String,
        #[arg(long)]
        worker: Option<String>,
        /// Repeat for planner, reviewer or researcher.
        #[arg(long, value_name = "ROLE=LANE")]
        role: Vec<String>,
        /// Repeat for read_file, list_dir, search_files, search_web or read_page.
        #[arg(long, value_name = "TOOL=LANE")]
        tool: Vec<String>,
    },
    /// Use a preset for automatic Native choices on this computer, including bots and routines.
    Use { name: String },
    /// Return to automatic model selection without removing any presets.
    Clear,
    /// Pin a complete preset to one agent's automatic Native chats and routines.
    #[cfg(feature = "full")]
    Pin { agent: String, name: String },
    /// Return one agent to the shared default.
    #[cfg(feature = "full")]
    Unpin { agent: String },
    /// Remove an inactive preset.
    Remove { name: String },
}

// Use the running owner's catalog so a typo cannot create a pin for a future bot.
#[cfg(feature = "full")]
fn pin(agent: &str, name: Option<&str>, json: bool) -> io::Result<ExitCode> {
    use crate::chat::{daemon, talk};
    use serde_json::json;
    let update = || -> Result<_, String> {
        let api = daemon::connect().map_err(|e| e.user_message())?;
        let agents = talk::agents(api.as_ref()).map_err(|e| e.message)?;
        let path = "/api/local/native-presets";
        let catalog = api.get(path).map_err(|e| e.message)?;
        let wanted = agent.trim();
        let id = if name.is_none() && catalog["pins"].get(wanted).is_some() {
            wanted // An archived bot can still be unpinned by ID.
        } else if let Some(a) = agents.iter().find(|a| a.id == wanted) {
            &a.id
        } else {
            let mut matching = agents.iter().filter(|a| a.name.eq_ignore_ascii_case(wanted));
            match (matching.next(), matching.next()) {
                (Some(a), None) => &a.id,
                _ => return Err("Choose an exact agent ID from eva agents list.".into()),
            }
        };
        let change = match name {
            Some(name) => json!({"action":"pin","agent":id,"name":name}),
            None => json!({"action":"unpin","agent":id}),
        };
        let body = json!({"revision":catalog["revision"],"change":change});
        let saved = api.post(path, &body).map_err(|e| e.message)?;
        Ok(json!({"agent":id,"preset":saved["pins"][id],"default":saved["active"]}))
    };
    match update() {
        Err(why) => emit_error(&why, json, 1),
        Ok(value) if json => print_json(&value),
        Ok(value) => {
            out_line(&format!("Agent {}  ·  {}", value["agent"].as_str().unwrap_or_default(),
                value["preset"].as_str().unwrap_or("Follow default")))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

pub(crate) fn run(action: Option<Action>, json: bool) -> io::Result<ExitCode> {
    let data = eva_data_dir();
    let change = match action.unwrap_or(Action::List) {
        Action::List => None,
        #[cfg(feature = "full")]
        Action::Pin { agent, name } => return pin(&agent, Some(&name), json),
        #[cfg(feature = "full")]
        Action::Unpin { agent } => return pin(&agent, None, json),
        Action::Add {
            name,
            primary,
            worker,
            role,
            tool,
        } => {
            let mut routes = std::collections::BTreeMap::new();
            for (values, supported) in [(role, presets::ROLES), (tool, presets::TOOLS)] {
                for value in values {
                    let Some((key, id)) =
                        value.split_once('=').filter(|(k, _)| supported.contains(k))
                    else {
                        return emit_error(
                            &format!("Use NAME=LANE for one of {}.", supported.join(", ")),
                            json,
                            1,
                        );
                    };
                    if routes.insert(key.to_string(), id.to_string()).is_some() {
                        return emit_error("Choose just one model per role or tool.", json, 1);
                    }
                }
            }
            Some(Change::Add {
                preset: Preset {
                    name,
                    primary,
                    worker,
                    routes,
                },
            })
        }
        Action::Use { name } => Some(Change::Use { name }),
        Action::Clear => Some(Change::Clear),
        Action::Remove { name } => Some(Change::Remove { name }),
    };
    let result = match change {
        None => presets::load(&data),
        Some(change) => presets::update(&data, change, |preset| {
            let (lanes, _) = crate::harness_cmd::load_resume_lanes(&data)?;
            crate::harness_cmd::preset_lane(&lanes, "primary", &preset.primary)?;
            if let Some(worker) = &preset.worker {
                crate::harness_cmd::preset_lane(&lanes, "worker", worker)?;
            }
            for id in preset.routes.values() {
                crate::harness_cmd::preset_lane(&lanes, "specialist", id)?;
            }
            Ok(())
        }),
    };
    match result {
        Err(why) => emit_error(&why, json, 1),
        Ok(catalog) if json => print_json(&catalog),
        Ok(catalog) => {
            out_line(&format!(
                "Native default  {}",
                catalog.active.as_deref().unwrap_or("Automatic")
            ))?;
            for item in &catalog.presets {
                out_line(&format!(
                    "{}  ·  Main {}  ·  Worker {}",
                    item.name,
                    item.primary,
                    item.worker.as_deref().unwrap_or("same as main")
                ))?;
                for (route, id) in &item.routes {
                    out_line(&format!("  {route} · {id}"))?;
                }
            }
            for (agent, name) in &catalog.pins {
                out_line(&format!("Agent {agent}  ·  {name}"))?;
            }
            if catalog.presets.is_empty() {
                out_line("Save one with eva native add NAME --primary LANE [--worker LANE].")?;
            } else {
                out_line("Use eva native use NAME to set the default for unpinned Native jobs on this computer.")?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
