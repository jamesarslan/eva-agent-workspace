//! The local daemon owns account setup, saved profiles and provider verification.
//! Project only the fields needed at the terminal, including in JSON mode.

use super::profiles::Profile;
use super::{
    emit_error, io, out_line, print_json, DaemonError, ExitCode, HarnessArg, TrustArg, Value,
    WorkApi, WorkStartArgs,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const UNAVAILABLE: &str =
    "This daemon did not confirm support for model connections. Check the running Eva version.";
const CHOOSE: &str = "Use an exact ID from `eva work connections` or choose default.";

#[derive(Deserialize, Serialize)]
pub(super) struct Report {
    model_connections: Vec<Account>,
    connection_support: Support,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) vendor_profiles: Option<Vec<Profile>>,
}

#[derive(Deserialize, Serialize)]
struct Account {
    id: String,
    label: String,
    provider: String,
    model: String,
    ready: bool,
    managed: bool,
}

#[derive(Deserialize, Serialize)]
struct Support {
    omp: Agent,
    freehand: Agent,
}

#[derive(Deserialize, Serialize)]
struct Agent {
    supported: bool,
}

// Keep the two OpenRouter ID formats separate from coding agent accounts.
fn valid_model_id(id: &str) -> bool {
    id.strip_prefix("mc_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || id.strip_prefix("lane:").is_some_and(|s| {
            (1..=96).contains(&s.len())
                && !s.to_ascii_lowercase().starts_with("sk-")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

fn valid_id(id: &str) -> bool {
    valid_model_id(id) || eva_plugins::profiles::valid_id(id)
}

pub(super) fn selected(session: &Value) -> Option<&str> {
    let id = session.get("model_connection")?.as_str()?;
    (!id.is_empty()).then_some(if valid_id(id) { id } else { "unavailable" })
}

pub(super) fn read(api: &dyn WorkApi) -> Result<Report, &'static str> {
    let body = api
        .get_json("/api/local/model-connections")
        .map_err(|err| match err {
            DaemonError::Unauthorized => "Eva could not authorize access to model connections.",
            DaemonError::NotFound { .. } | DaemonError::InvalidJson(_) => UNAVAILABLE,
            _ => "Could not read model connections from Eva. Check the local daemon.",
        })?;
    let mut report: Report = serde_json::from_value(body).map_err(|_| UNAVAILABLE)?;
    let mut ids = HashSet::new();
    for profile in report.vendor_profiles.iter().flatten() {
        if !profile.valid() || !ids.insert(&profile.id) {
            return Err(UNAVAILABLE);
        }
    }
    for account in &mut report.model_connections {
        if !valid_model_id(&account.id)
            || account.managed != account.id.starts_with("mc_")
            || !ids.insert(&account.id)
            || account.provider != "OpenRouter"
            || account.model != "openrouter/free"
        {
            return Err(UNAVAILABLE);
        }
        // CLI lane labels need not have passed the Models name validation.
        let name = account.label.trim();
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || name.chars().count() > 48
            || name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || lower.contains("sk-")
            || lower.starts_with("bearer ")
            || name.contains("://")
        {
            account.label = "(unnamed)".into();
        } else {
            account.label = name.into();
        }
    }
    Ok(report)
}

pub(super) fn list(api: &dyn WorkApi, json: bool) -> io::Result<ExitCode> {
    let report = match read(api) {
        Ok(report) => report,
        Err(message) => return emit_error(message, json, 1),
    };
    if json {
        return print_json(&report);
    }
    let support = &report.connection_support;
    let status = |agent: &Agent| {
        if agent.supported {
            "supported"
        } else {
            "unavailable"
        }
    };
    out_line(&format!(
        "OpenRouter Free    OMP {}  FreeHand {}",
        status(&support.omp),
        status(&support.freehand)
    ))?;
    if report.model_connections.is_empty()
        && report.vendor_profiles.as_ref().is_none_or(Vec::is_empty)
    {
        out_line("No saved accounts. Add one in Models or use 'eva accounts add --help'.")?;
    }
    for profile in report.vendor_profiles.iter().flatten() {
        out_line(&profile.line())?;
    }
    for a in report.model_connections {
        let ready = if a.ready { "saved" } else { "unavailable" };
        let source = if a.managed { "Models" } else { "CLI" };
        out_line(&format!(
            "{}  {}  {} Free  {ready}  {source}",
            a.id, a.label, a.provider
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn requested(args: &WorkStartArgs) -> Option<&str> {
    args.connection
        .as_deref()
        .map(|id| if id == "default" { "" } else { id })
}

pub(super) fn check_start(api: &dyn WorkApi, args: &WorkStartArgs) -> Result<(), &'static str> {
    let Some(id) = args.connection.as_deref() else {
        return Ok(());
    };
    if id != "default" && !valid_id(id) {
        return Err(CHOOSE);
    }
    // Older daemons silently ignore unknown JSON fields. Require the complete
    // account contract before sending any prompt, even for an explicit reset.
    let report = read(api)?;
    if id == "default" {
        return Ok(());
    }
    if args.advisor || !matches!(args.preset.as_deref().unwrap_or("").trim(), "" | "default") {
        return Err("A named account requires the default preset and Advisor off.");
    }
    if eva_plugins::profiles::valid_id(id) {
        let profile = report
            .vendor_profiles
            .iter()
            .flatten()
            .find(|p| p.id == id)
            .ok_or(CHOOSE)?;
        if args.harness.map(HarnessArg::as_str) != Some(profile.agent.as_str()) {
            return Err(
                "Specify --harness with the agent shown for this ID in 'eva work connections'.",
            );
        }
        if profile.in_use && !profile.ready {
            return Err("An account change is in progress. Check again when it finishes.");
        }
        if !profile.ready {
            return Err("This agent account is unavailable. Use 'eva accounts check ID'.");
        }
        if profile.agent == "freehand"
            && (!report.connection_support.freehand.supported
                || matches!(args.trust, Some(TrustArg::Strict | TrustArg::Ask)))
        {
            return Err(
                "FreeHand cannot ask for approval. Choose an agent that supports approvals.",
            );
        }
        return Ok(());
    }
    let account = report
        .model_connections
        .iter()
        .find(|a| a.id == id)
        .ok_or(CHOOSE)?;
    if !account.ready {
        return Err("That account is unavailable. Check it in Models or in its CLI setup.");
    }
    let support = report.connection_support;
    // The daemon resolves an omitted harness from the saved project profile.
    let supported = match args.harness {
        Some(HarnessArg::Omp) => support.omp.supported,
        Some(HarnessArg::Freehand) => {
            if matches!(args.trust, Some(TrustArg::Strict | TrustArg::Ask)) {
                return Err(
                    "FreeHand cannot ask for approval. Choose an agent that supports approvals.",
                );
            }
            support.freehand.supported
        }
        Some(_) => return Err("Named accounts require OMP or FreeHand."),
        None if args.project.as_deref().unwrap_or("").trim().is_empty() => support.omp.supported,
        None => support.omp.supported || support.freehand.supported,
    };
    if !supported {
        return Err(
            "Model connections are unavailable for this agent. Check `eva work connections`.",
        );
    }
    Ok(())
}
