//! Single-use SSH companion to Watch. Only the directly signed-in desktop
//! owner can request it. Remote folders are separate from local projects.
//! No process argv, terminal text or prompts are included in a listing.
pub(crate) mod host;
pub(crate) mod inventory;
use super::{reply, Monitor};
use crate::{agent_spaces, db::EvaDb};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Result<T> = std::result::Result<T, &'static str>;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SSH:&str="Check the SSH connection and install the matching Eva helper under Computers. Refresh the session list before trying an action again.";
const CHECK: &str = "Check the remote folder and action.";
const FOLDER:&str="Choose a project folder below the SSH home directory. Use a real path without links, hidden folders or parent steps.";
const STALE: &str = "The folder or session changed. Check the folder again.";
const INPUT:&str="Use one line of ordinary text, up to 2,000 characters, without control characters or commands.";
const LOCKED: &str = "This session only supports preview. Open its original terminal to interact.";
const MAX: u64 = 192 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    target: String,
    folder: String,
    action: Action,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Preview {
        key: String,
        id: String,
    },
    Presets {
        key: String,
    },
    Start {
        key: String,
        preset: String,
        stamp: String,
        ticket: String,
        confirmed: bool,
    },
    Send {
        key: String,
        id: String,
        stamp: String,
        text: String,
        confirmed: bool,
    },
    Interrupt {
        key: String,
        id: String,
        stamp: String,
        confirmed: bool,
    },
}
impl Action {
    fn key(&self) -> Option<&str> {
        match self {
            Self::List => None,
            Self::Presets { key }
            | Self::Preview { key, .. }
            | Self::Start { key, .. }
            | Self::Send { key, .. }
            | Self::Interrupt { key, .. } => Some(key),
        }
    }
    fn kind(&self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Preview { .. } => "preview",
            Self::Presets { .. } => "presets",
            Self::Start { .. } => "start",
            Self::Send { .. } => "send",
            Self::Interrupt { .. } => "interrupt",
        }
    }
    fn validate(&self) -> Result<()> {
        match self {
            Self::Start {
                confirmed: true,
                preset,
                ticket,
                stamp,
                ..
            } if name(preset) && valid_hex(ticket, 32) && valid_hex(stamp, 64) => Ok(()),
            Self::Send {
                id,
                text,
                stamp,
                confirmed: true,
                ..
            } if valid_hex(id, 16) && valid_hex(stamp, 64) => {
                let input = super::Input {
                    project: String::new(),
                    id: id.clone(),
                    action: "send".into(),
                    text: Some(text.clone()),
                };
                super::prompt(&input).map(|_| ()).map_err(|_| INPUT)
            }
            Self::Interrupt {
                confirmed: true,
                id,
                stamp,
                ..
            } if valid_hex(id, 16) && valid_hex(stamp, 64) => Ok(()),
            Self::Preview { id, .. } if valid_hex(id, 16) => Ok(()),
            Self::List | Self::Presets { .. } => Ok(()),
            _ => Err(CHECK),
        }
    }
}
fn valid_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn brief(text: &str, preset: &str) -> bool {
    (preset.is_empty() || name(preset))
        && super::prompt(&super::Input {
            project: String::new(),
            id: String::new(),
            action: "send".into(),
            text: Some(text.to_owned()),
        })
        .is_ok()
}
fn name(s: &str) -> bool {
    s.len() <= 96
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: String,
    folder: String,
    action: Action,
}

pub(crate) fn valid_folder(s: &str) -> bool {
    !s.is_empty()
        && s != "~"
        && s.len() <= 1024
        && s.trim() == s
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c,'#'|'$'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        && s.trim_start_matches('/')
            .split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && p.len() <= 255)
        && !s.starts_with("//")
}

async fn exchange(db: &EvaDb, r: Request) -> Result<Value> {
    use tokio::process::Command;
    if !valid_folder(&r.folder) {
        return Err(FOLDER);
    }
    r.action.validate()?;
    if let Action::Send { text, .. } = &r.action {
        if db.secrets_vault.unsafe_for_memory(text) {
            return Err("Remove keys and passwords before sending.");
        }
    }
    let bytes = serde_json::to_vec(&Envelope {
        version: VERSION.into(),
        folder: r.folder,
        action: r.action,
    })
    .map_err(|_| CHECK)?;
    if bytes.len() > 16384 {
        return Err(CHECK);
    }
    let mut cmd =
        Command::from(crate::agent_screen::remote_command(db, &r.target).map_err(|_| SSH)?);
    let mut child=cmd.kill_on_drop(true).arg(r#"exec env EVA_HOME="$HOME/.local/share/eva-screens" "$HOME/.local/lib/eva/screen/eva-d" work-host"#).spawn().map_err(|_|SSH)?;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let mut writer = child.stdin.take().ok_or(SSH)?;
        writer.write_all(&bytes).await.map_err(|_| SSH)?;
        drop(writer);
        let mut response = Vec::new();
        child
            .stdout
            .take()
            .ok_or(SSH)?
            .take(MAX + 1)
            .read_to_end(&mut response)
            .await
            .map_err(|_| SSH)?;
        if response.len() > MAX as usize || !child.wait().await.is_ok_and(|s| s.success()) {
            return Err(SSH);
        }
        let reply: Value = serde_json::from_slice(&response).map_err(|_| SSH)?;
        if reply["version"] != VERSION || !reply["data"].is_object() {
            return Err(SSH);
        }
        Ok(reply["data"].clone())
    })
    .await
    .map_err(|_| SSH)?
}

pub(super) async fn handle(
    State(st): State<Monitor>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    req: std::result::Result<Json<Request>, JsonRejection>,
) -> Response {
    if !st.signed_in
        || !st.cfg.terminal.enabled
        || !agent_spaces::same_desktop(peer, &headers)
        || crate::terminal_api::verify_ws_origin(&headers).is_err()
    {
        return super::DENIED.into_response();
    }
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) if crate::memory::memory_owner(&st.cfg, &actor) => actor,
        _ => return super::DENIED.into_response(),
    };
    let Ok(Json(body)) = req else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":CHECK}))).into_response();
    };
    let kind = body.action.kind();
    let pool = if matches!(kind, "start" | "send" | "interrupt") {
        &st.writes
    } else {
        &st.scans
    };
    let Ok(_slot) = pool.try_acquire() else {
        return super::BUSY.into_response();
    };
    let response = exchange(&st.db, body).await;
    if !matches!(kind, "list" | "presets") {
        st.db.append_audit(
            &actor,
            "remote_watch",
            &format!(
                "action={kind} success={}",
                response.as_ref().is_ok_and(|v| v.get("error").is_none())
            ),
        );
    }
    match response {
        Ok(v) if v.get("error").is_some() => (StatusCode::CONFLICT, reply(v)).into_response(),
        Ok(v) => reply(v),
        Err(e) => (StatusCode::BAD_REQUEST, reply(json!({"error":e}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn text_requires_a_current_preview_and_explicit_review() {
        let mut a = json!({"op":"send","key":"dir","id":"a".repeat(16),"stamp":"c".repeat(64),"text":"Briefly summarize the test","confirmed":true});
        let valid = |v: &Value| {
            serde_json::from_value::<Action>(v.clone()).is_ok_and(|a| a.validate().is_ok())
        };
        assert!(valid(&a));
        a["confirmed"] = false.into();
        assert!(!valid(&a));
        a["confirmed"] = true.into();
        for text in ["  /run", "!cmd", "Enter\r", "a\nb", "\u{1b}", ""] {
            a["text"] = text.into();
            assert!(!valid(&a));
        }
        let mut launch = json!({"op":"start","key":"dir","ticket":"b".repeat(32),"stamp":"a".repeat(64),"preset":"demo-1","confirmed":true});
        assert!(valid(&launch));
        for name in ["--fast", "test;exit", "x y", "../escape", "#(tool)"] {
            launch["preset"] = name.into();
            assert!(!valid(&launch));
        }
        launch["preset"] = "demo".into();
        launch["command"] = "shell".into();
        assert!(!valid(&launch));
    }
    #[test]
    fn restrict_remote_roots_and_format_expansion() {
        for raw in [
            "/",
            ".",
            "~",
            "//repo",
            "../repo",
            "A//B",
            "~/.ssh",
            "a/../b",
            "a#(x)",
            "a\nb",
            "A/../.config",
            "../r",
            "dir/$HOME",
        ] {
            assert!(!valid_folder(raw));
        }
        for raw in ["~/work/demo", "/home/user/demo", "work spaces/test-repo"] {
            assert!(valid_folder(raw));
        }
    }
}
