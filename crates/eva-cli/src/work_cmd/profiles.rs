//! The local daemon owns account records. The vendor's program owns sign-in.
//! Never parse or capture the program's output, even on failure.
use super::{connect_work_api, connections, DaemonError, WorkApi};
use crate::{emit_error, out_line, print_json};
use clap::Subcommand;
use eva_plugins::profiles as vendor;
use eva_setup::{RealHost, SetupHost};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, IsTerminal};
use std::process::ExitCode;

const PATH: &str = "/api/local/agent-profiles";
const UNCONFIRMED: &str =
    "Eva could not confirm the requested account. Check 'eva accounts list' before retrying.";
const LOGIN_FAILED: &str =
    "Sign-in failed or was cancelled. Check the account with 'eva accounts check ID'.";
const CHOOSE: &str = "Use an exact ID from 'eva accounts list'.";

#[derive(Subcommand)]
pub(crate) enum Action {
    /// List saved sign-ins, their IDs and readiness.
    List,
    /// Link an existing sign-in or create a separate profile.
    ///
    /// For a link, run 'eva accounts check ID'. For a separate profile, omit
    /// both --existing and --profile, then run 'eva accounts login ID'.
    /// Replace ID with the vp_ ID printed by this command.
    Add {
        /// Agent installed on the computer running Eva.
        #[arg(long, value_name = "codex|claude|omp|freehand")]
        agent: String,
        /// Unique display name, up to 48 characters.
        #[arg(long)]
        name: String,
        /// Link an existing named OMP profile, e.g. --profile research. No paths.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Link the agent's current sign-in. For OMP this selects its default profile.
        #[arg(long, conflicts_with = "profile")]
        existing: bool,
    },
    /// Check readiness. An unavailable account returns a nonzero exit code.
    Check {
        /// Exact vp_ ID from 'eva accounts list'.
        id: String,
    },
    /// Sign in to a separate profile in an interactive terminal on the Eva host.
    ///
    /// Run without --json. For a linked sign-in, use 'eva accounts check ID'.
    Login {
        /// Exact vp_ ID of a separate profile from 'eva accounts list'.
        id: String,
        /// Use the device sign-in flow for Codex.
        #[arg(long)]
        device: bool,
    },
    /// Unlink an account from Eva. The agent keeps its sign-in and files.
    Remove {
        /// Exact vp_ ID from 'eva accounts list'.
        id: String,
        /// Required. Confirm removal of this exact account.
        #[arg(long)]
        confirm: bool,
    },
}

// Project only public fields. The OMP profile name is needed to start its
// sign-in program but is never part of terminal or JSON output.
#[derive(Deserialize, Serialize)]
pub(super) struct Profile {
    pub(super) id: String,
    pub(super) agent: String,
    label: String,
    pub(super) ready: bool,
    installed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    existing: bool,
    #[serde(skip_serializing)]
    profile: Option<String>,
    #[serde(skip_serializing)]
    program_id: Option<String>,
    #[serde(skip_serializing)]
    state: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) in_use: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}
fn valid_agent(value: &str) -> bool {
    matches!(value, "codex" | "claude" | "omp" | "freehand")
}

impl Profile {
    pub(super) fn valid(&self) -> bool {
        vendor::matches_link(
            &self.id,
            &self.agent,
            self.profile.as_deref(),
            self.existing,
        ) && vendor::valid_label(&self.label)
            && (!self.ready || self.installed)
    }

    fn needs_claude_update(&self) -> bool {
        self.agent == "claude" && !self.ready && self.state.as_deref() == Some("claude_update")
    }

    // Only show known recovery steps. The daemon's free-form detail stays private.
    fn recovery(&self) -> Option<&'static str> {
        match self.state.as_deref()? {
            "changed" => {
                Some("account changed · restore the original sign-in or add a new account")
            }
            "multiple" => Some("choose an OMP profile with one signed-in provider account"),
            "timeout" => Some("check timed out · check the agent installation and try again"),
            "unavailable" => Some("account unavailable · review it in Models"),
            _ => None,
        }
    }

    pub(super) fn line(&self) -> String {
        let status = if self.in_use && !self.ready {
            "busy"
        } else if !self.installed {
            "agent unavailable"
        } else if self.needs_claude_update() {
            "use Claude Code 2.1.268 or newer and check again"
        } else if self.in_use {
            "ready · in use"
        } else if self.ready {
            "ready"
        } else {
            self.recovery().unwrap_or("check sign-in")
        };
        let kind = if self.existing { "linked" } else { "separate" };
        format!(
            "{}  {}  {}  {kind}  {status}",
            self.id, self.label, self.agent
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_list_explains_linked_and_separate_profiles_without_echoing_details() {
        for (state, expected) in [
            ("changed", "restore the original"),
            ("multiple", "one signed-in provider"),
            ("timeout", "timed out"),
            ("unavailable", "Models"),
            ("unknown status", "check sign-in"),
        ] {
            let mut row: Profile = serde_json::from_value(json!({
                "id":"vp_0123456789abcdef0123456789abcdef", "agent":"omp", "label":"Studio",
                "existing":true, "profile":"research", "ready":false, "installed":true,
                "state":state, "detail":"unused text",
            }))
            .unwrap();
            assert!(row.valid());
            let text = row.line();
            assert!(text.contains("linked") && text.contains(expected), "{text}");
            assert!(!text.contains("unused text") && !text.contains("unknown status"));
            assert!(serde_json::to_value(&row).unwrap().get("state").is_none());
            row.existing = false;
            row.profile = Some(format!("eva-{}", &row.id[3..]));
            assert!(row.valid() && row.line().contains("separate"));
        }
    }

    #[test]
    fn old_claude_status_suggests_an_update_without_exposing_daemon_text() {
        let row: Profile = serde_json::from_value(json!({
            "id": "vp_0123456789abcdef0123456789abcdef",
            "agent": "claude", "label": "Studio", "ready": false, "installed": true,
            "state": "claude_update", "detail": "private text"
        }))
        .unwrap();
        assert!(row.valid());
        assert!(row.line().contains("2.1.268"));
        assert!(!row.line().contains("private text"));
        let public = serde_json::to_value(row).unwrap();
        assert!(public.get("state").is_none());
        assert!(public.get("detail").is_none());
    }
}

impl Action {
    // Refuse unsafe input before connecting, including when the daemon is down.
    pub(super) fn validate(
        &self,
        json: bool,
        worker: bool,
        terminal: bool,
    ) -> Result<(), &'static str> {
        if worker && !matches!(self, Self::List | Self::Check { .. }) {
            return Err("Only a person at this computer can change agent accounts. Open a terminal yourself.");
        }
        match self {
            Self::List => {}
            Self::Add {
                agent,
                name,
                profile,
                ..
            } => {
                if !valid_agent(agent) {
                    return Err("Choose codex, claude, omp or freehand for --agent.");
                }
                if !vendor::valid_label(name.trim()) {
                    return Err("Choose a short display name such as Personal.");
                }
                if profile
                    .as_deref()
                    .is_some_and(|p| agent != "omp" || !vendor::valid_profile(p))
                {
                    return Err("Use --profile only with an existing OMP profile name. Omit it to create a new profile.");
                }
            }
            Self::Login { .. } if json || !terminal => {
                return Err("Sign-in requires an interactive terminal. Run 'eva accounts login ID' without --json.");
            }
            Self::Remove { confirm: false, .. } => {
                return Err("Review 'eva accounts list' and use 'eva accounts remove ID --confirm' to remove one account.");
            }
            Self::Check { id } | Self::Login { id, .. } | Self::Remove { id, .. } => {
                if !vendor::valid_id(id) {
                    return Err(CHOOSE);
                }
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Reply {
    List { vendor_profiles: Vec<Profile> },
    One { profile: Profile },
    Removed { removed: bool },
}

fn post(api: &dyn WorkApi, body: Value) -> Result<Value, &'static str> {
    api.post_json(PATH, &body).map_err(|err| match err {
        DaemonError::Unauthorized => "Eva could not authorize access to agent accounts.",
        DaemonError::Conflict(_) => {
            "The account is in use or has changed. Check active sessions and 'eva accounts list'."
        }
        DaemonError::BadRequest { .. } => {
            "Eva declined the request. Check the name, account and agent setup."
        }
        DaemonError::NotFound { .. } => "Check the account ID and the running Eva version.",
        _ => UNCONFIRMED,
    })
}

/// A ChatGPT sign-in of Codex that is saved in Eva.
pub(crate) struct CodexAccount {
    pub(crate) id: String,
    pub(crate) label: String,
    /// It is the sign-in that Codex itself uses, with a name.
    pub(crate) linked: bool,
}

/// The account that `eva accounts list` shows with this name or ID. `None` when Eva is not running.
pub(crate) fn codex_account(name: &str) -> Result<Option<CodexAccount>, String> {
    let Ok(api) = super::connect_work_api() else { return Ok(None) };
    let found = connections::read(api.as_ref())?.vendor_profiles.unwrap_or_default().into_iter()
        .find(|p| p.agent == "codex" && (p.id == name || p.label.eq_ignore_ascii_case(name)));
    match found {
        None => Err(format!("There is no ChatGPT account called \"{name}\". See eva accounts list, or use --account chatgpt.")),
        Some(p) if !p.ready => Err(format!("The account \"{}\" is not ready. Check it with: eva accounts check {}", p.label, p.id)),
        Some(p) => Ok(Some(CodexAccount { id: p.id, label: p.label, linked: p.existing })),
    }
}

fn one(api: &dyn WorkApi, body: Value) -> Result<Profile, &'static str> {
    let mut reply = post(api, body)?;
    let row = reply.get_mut("profile").ok_or(UNCONFIRMED)?.take();
    let profile: Profile = serde_json::from_value(row).map_err(|_| UNCONFIRMED)?;
    profile.valid().then_some(profile).ok_or(UNCONFIRMED)
}

pub(super) fn execute(
    api: &dyn WorkApi,
    action: &Action,
    login: impl FnOnce(&Profile, bool) -> Result<(), &'static str>,
) -> Result<Reply, &'static str> {
    let profile = match action {
        Action::List => {
            let vendor_profiles = connections::read(api)?.vendor_profiles
                .ok_or("This daemon did not confirm support for agent accounts. Check the running Eva version.")?;
            return Ok(Reply::List { vendor_profiles });
        }
        Action::Remove { id, .. } => {
            let result = post(api, json!({"action":"remove","id":id}))?;
            if result["removed"] != true {
                return Err(UNCONFIRMED);
            }
            return Ok(Reply::Removed { removed: true });
        }
        Action::Add {
            agent,
            name,
            profile,
            existing,
        } => {
            let mut body = json!({"action":"add","agent":agent,"label":name.trim()});
            if *existing {
                body["existing"] = json!(true);
            }
            if let Some(name) = profile {
                body["profile"] = json!(name);
            }
            let row = one(api, body)?;
            let matches = match (profile, &row.profile) {
                // matches_profile already checked the generated suffix against the ID.
                (None, Some(actual)) => {
                    if *existing {
                        actual == "default"
                    } else {
                        actual.starts_with("eva-")
                    }
                }
                (given, actual) => given == actual,
            };
            if row.agent != *agent
                || row.label != name.trim()
                || !matches
                || row.existing != (*existing || profile.is_some())
            {
                return Err(UNCONFIRMED);
            }
            row
        }
        Action::Check { id } | Action::Login { id, .. } => {
            let prepared = if let Action::Login { device, .. } = action {
                let row = current(api, id)?;
                if row.existing {
                    return Err("Use the existing agent sign-in, then check this account.");
                }
                if *device && row.agent != "codex" {
                    return Err("Only Codex supports --device.");
                }
                if !row.installed {
                    return Err("Install this coding agent on the computer running Eva first.");
                }
                login(&row, *device)?;
                Some(row)
            } else {
                None
            };
            let row = one(api, json!({"action":"check","id":id}))?;
            if row.id != *id
                || prepared.as_ref().is_some_and(|p| {
                    row.agent != p.agent
                        || row.profile != p.profile
                        || row.label != p.label
                        || row.existing != p.existing
                        || row.program_id != p.program_id
                })
            {
                return Err(UNCONFIRMED);
            }
            row
        }
    };
    Ok(Reply::One { profile })
}

fn current(api: &dyn WorkApi, id: &str) -> Result<Profile, &'static str> {
    connections::read(api)?
        .vendor_profiles
        .ok_or(UNCONFIRMED)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or(UNCONFIRMED)
}

const INSTALLATION:&str="The terminal and Eva must use the same local agent and profile folder. Check the agent installation on the computer running Eva.";

fn program(row: &Profile, dir: &std::path::Path) -> Result<std::path::PathBuf, &'static str> {
    let Some(tag) = row.program_id.as_deref() else {
        return Err(INSTALLATION);
    };
    let agent = &row.agent;
    let name = if cfg!(windows) {
        format!("{agent}.exe")
    } else {
        agent.clone()
    };
    let custom = std::env::var(format!("WB_{}_BIN", agent.to_ascii_uppercase()))
        .ok()
        .map(|s| std::path::PathBuf::from(s.trim()));
    let home = RealHost::new().home_dir();
    let mut candidates = custom
        .into_iter()
        .chain(crate::program_lookup::find_program(&name));
    let local = [".local/bin", ".cargo/bin", ".pi/agent/bin", ".bun/bin"]
        .into_iter()
        .map(|d| home.join(d).join(&name))
        .filter(|_| !crate::program_lookup::fixed_paths_disabled());
    candidates
        .by_ref()
        .chain(local)
        .find(|p| {
            (!cfg!(windows)
                || p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
                && vendor::program_id(p, dir, &row.id).as_deref() == Some(tag)
        })
        .ok_or(INSTALLATION)
}

fn login(api: &dyn WorkApi, row: &Profile, device: bool) -> Result<(), &'static str> {
    let data_dir = crate::setup_cmd::daemon_data_dir(&RealHost::new().home_dir());
    let bin = program(row, &data_dir)?;
    let _guard = vendor::profile_guard(&data_dir, &row.id, true)?;
    // Removal between preflight and lock acquisition must win. A lock on a
    // different folder cannot make the daemon report this account as in use.
    let latest = current(api, &row.id)?;
    if !latest.installed
        || latest.existing
        || latest.agent != row.agent
        || latest.profile != row.profile
        || latest.label != row.label
        || latest.program_id != row.program_id
        || !latest.in_use
        || vendor::program_id(&bin, &data_dir, &row.id) != latest.program_id
    {
        return Err(UNCONFIRMED);
    }
    let mut cmd = vendor::login_command(
        &bin,
        &data_dir,
        &row.id,
        &row.agent,
        row.profile.as_deref(),
        device,
    )?;
    if !cmd.status().is_ok_and(|status| status.success()) {
        return Err(LOGIN_FAILED);
    }
    Ok(())
}

pub(crate) fn run(action: Option<Action>, json: bool, worker: bool) -> io::Result<ExitCode> {
    let action = action.unwrap_or(Action::List);
    let terminal =
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal();
    if let Err(message) = action.validate(json, worker, terminal) {
        return emit_error(message, json, 1);
    }
    let Ok(api) = connect_work_api() else {
        return emit_error(
            crate::overview_cmd::NOT_RUNNING,
            json,
            1,
        );
    };
    let reply = match execute(api.as_ref(), &action, |row, device| {
        login(api.as_ref(), row, device)
    }) {
        Ok(reply) => reply,
        Err(message) => return emit_error(message, json, 1),
    };
    let output_status = if json {
        print_json(&reply)?
    } else {
        match &reply {
            Reply::List { vendor_profiles } => {
                if vendor_profiles.is_empty() {
                    out_line("No coding agent accounts. Use 'eva accounts add --help'.")?;
                }
                for row in vendor_profiles {
                    out_line(&row.line())?;
                }
            }
            Reply::One { profile } => {
                out_line(&profile.line())?;
                if profile.in_use && !profile.ready {
                    out_line("An account change is in progress. Check again when it finishes.")?;
                } else if profile.needs_claude_update() {
                    out_line("Claude Code did not report its profile folder.")?;
                } else if !profile.installed {
                    out_line(
                        "Install the coding agent on this computer, then check this account again.",
                    )?;
                } else if !profile.ready && profile.recovery().is_none() {
                    let id = &profile.id;
                    if profile.existing {
                        out_line(&format!(
                            "If needed, sign in with the agent on the Eva host. Run 'eva accounts check {id}'."
                        ))?;
                    } else {
                        out_line(&format!("To sign in, run 'eva accounts login {id}'."))?;
                    }
                }
            }
            Reply::Removed { .. } => out_line("Account removed from Eva.")?,
        }
        ExitCode::SUCCESS
    };
    if matches!(action, Action::Check { .. } | Action::Login { .. })
        && matches!(reply, Reply::One { profile } if !profile.ready)
    {
        return Ok(ExitCode::FAILURE);
    }
    Ok(output_status)
}
