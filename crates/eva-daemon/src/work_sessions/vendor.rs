//! Each named coding agent holds a lease until its driver stops. Event
//! subscribers can retain the session without keeping the account busy.
use super::*;
use crate::agent_profiles;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, Weak};

pub(super) type Lease = Arc<agent_profiles::Selected>;
pub(super) const CHANGED: &str =
    "Eva could not confirm the selected account. Check it in Models before resuming.";
pub(super) const CONTEXT: &str =
    "The agent did not confirm the original conversation. Check the session before retrying.";
pub(super) const FAILED: &str =
    "The selected agent stopped. Check the account and completed steps before retrying.";

#[derive(Default)]
pub(super) struct Binding {
    selected: OnceLock<Weak<agent_profiles::Selected>>,
    pub(super) freehand: OnceLock<(PathBuf, String)>,
    epoch: AtomicU64,
}

impl Binding {
    pub(super) fn attach(&self, selected: &Lease) -> Result<(), &'static str> {
        self.selected
            .set(Arc::downgrade(selected))
            .map_err(|_| CHANGED)
    }

    pub(super) fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn ticket(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub(super) async fn admit(
        &self,
        live: &LiveWorkSession,
        driver: Option<&DriverControl>,
    ) -> Result<(), &'static str> {
        let selection = self.selected.get().and_then(Weak::upgrade).ok_or(CHANGED)?;
        check(live, &selection).await?;
        match driver {
            Some(DriverControl::Omp(client)) => {
                let sid = live
                    .inner
                    .lock()
                    .ok()
                    .and_then(|g| g.harness_session_id.clone());
                omp_state(&selection, client, sid.as_deref(), false).await?;
            }
            Some(DriverControl::Queued { .. }) => {}
            None => return Err(CHANGED),
        }
        Ok(())
    }
}

pub(super) fn id_ok(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}

pub(super) fn known_session(agent: HarnessKind, sid: Option<&str>) -> bool {
    match agent {
        HarnessKind::Freehand => sid.is_some_and(valid_acp_id),
        HarnessKind::Codex | HarnessKind::Claude | HarnessKind::Omp => sid.is_some_and(id_ok),
        HarnessKind::Eva | HarnessKind::Acp(_) => false,
    }
}

async fn check(live: &LiveWorkSession, account: &Lease) -> Result<(), &'static str> {
    account.recheck().await?;
    if let Some((home, sid)) = live.vendor.freehand.get() {
        verify_freehand_route(home, &live.cwd, sid)?;
    }
    if !live.is_live() {
        return Err(CHANGED);
    }
    agent_profiles::compatible(
        live.harness.as_str(),
        &live.preset,
        live.advisor,
        live.sandbox_enabled,
        live.trust_mode(),
        eva_worklevel::current_level(&live.db.data_dir()),
    )
}

// Bind before any agent arguments (OMP profile flags come first) and restore
// only Eva's deliberate worker marks after the cleared environment.
pub(super) fn command(
    live: &LiveWorkSession,
    bin: &Path,
    args: &[String],
    level: WorkLevel,
    account: Option<&Lease>,
) -> Result<std::process::Command, String> {
    let start = starts_in(live, args)?;
    if let Some(selected) = account {
        if !live.is_live() || level != eva_worklevel::current_level(&live.db.data_dir()) {
            return Err(CHANGED.into());
        }
        agent_profiles::compatible(
            live.harness.as_str(),
            &live.preset,
            live.advisor,
            live.sandbox_enabled,
            live.trust_mode(),
            level,
        )?;
        let mut cmd = std::process::Command::new(selected.bin());
        crate::hide_console_window(&mut cmd);
        selected.bind(&mut cmd)?;
        if live.harness == HarnessKind::Omp {
            cmd.arg("--no-extensions");
        }
        let mut launch_args = args.to_vec();
        selected.apply_model(Some(&live.choice().agent_model), &mut launch_args)?;
        cmd.args(launch_args)
            .current_dir(start)
            .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
            .env("EVA_WORK_LEVEL", level.as_str());
        Ok(cmd)
    } else if agent_profiles::is_vendor(&live.model_connection) {
        Err(CHANGED.into())
    } else {
        let mut launch_args = args.to_vec();
        agent_profiles::choice::apply(live.harness.as_str(), Some(&live.choice().agent_model), "", &mut launch_args)?;
        build_sandboxed_command(
            bin,
            &launch_args,
            &live.cwd,
            &start,
            live.sandbox_enabled,
            live.harness.as_str(),
            level,
        )
    }
}

/// The folder of the session, or one of Eva beside it for OMP while the person did not trust the
/// project. This also holds for the look at OMP's settings, which comes before the switches.
fn starts_in(live: &LiveWorkSession, args: &[String]) -> Result<PathBuf, String> {
    let beside = if live.harness == HarnessKind::Omp && args.first().is_some_and(|word| word == "config") {
        eva_trust::omp_beside(&live.db.data_dir(), &live.cwd)?
    } else {
        None
    };
    Ok(beside.unwrap_or_else(|| eva_trust::starts_in(args, &live.cwd).to_path_buf()))
}

pub(super) async fn omp_state(
    account: &Lease,
    client: &OmpRpcClient,
    sid: Option<&str>,
    prior: bool,
) -> Result<Value, &'static str> {
    let state = client.get_state().await.map_err(|_| CHANGED)?;
    let wanted = account.omp_provider().ok_or(CHANGED)?;
    if state["model"]["provider"].as_str() != Some(wanted) {
        return Err(CHANGED);
    }
    if !sid.is_some_and(id_ok)
        || state["sessionId"].as_str() != sid
        || (prior && state["messageCount"].as_u64().unwrap_or(0) == 0)
    {
        return Err(CONTEXT);
    }
    Ok(state)
}

fn valid_acp_id(id: &str) -> bool {
    // FreeHand's native date-time and random suffix.
    id.len() == 22
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 15 => b == b'-',
            16.. => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
            _ => b.is_ascii_digit(),
        })
}

pub(super) fn acp_update(frame: &Value, id: &str, request: i64) -> bool {
    if frame["jsonrpc"] != "2.0" {
        return false;
    }
    if frame["method"] == "session/update" {
        return frame["params"]["sessionId"] == id;
    }
    frame["id"] == request
        && frame.get("error").is_none()
        && matches!(
            frame["result"]["stopReason"].as_str(),
            Some("end_turn" | "cancelled" | "refusal" | "max_turn_requests" | "max_tokens")
        )
}

// Codex assigns the UUID on turn one. Claude receives Eva's UUID at
// launch. A clean process exit alone does not confirm the requested turn.
#[derive(Default)]
pub(super) struct Conversation {
    confirmed: bool,
    complete: bool,
}

impl Conversation {
    pub(super) fn accept(
        &mut self,
        live: &LiveWorkSession,
        expected: Option<&str>,
        event: &Value,
    ) -> Result<(), &'static str> {
        let kind = event["type"].as_str().ok_or(FAILED)?;
        if event["is_error"] == true
            || !event["error"].is_null()
            || matches!(kind, "turn.failed" | "error")
        {
            return Err(FAILED);
        }
        let sid = match live.harness {
            HarnessKind::Codex if kind == "thread.started" => Some(&event["thread_id"]),
            HarnessKind::Claude => event.get("session_id"),
            _ => None,
        };
        if let Some(value) = sid {
            let id = value.as_str().filter(|s| id_ok(s)).ok_or(CONTEXT)?;
            if let Some(prior) = expected {
                if id != prior {
                    return Err(CONTEXT);
                }
            } else if live.harness == HarnessKind::Codex && !self.confirmed {
                live.set_harness_session_id(id.to_string());
            } else {
                return Err(CONTEXT);
            }
            self.confirmed = true;
        }
        if !self.confirmed {
            return Err(CONTEXT);
        }
        self.complete |= matches!(
            (live.harness, kind),
            (HarnessKind::Codex, "turn.completed") | (HarnessKind::Claude, "result")
        );
        Ok(())
    }

    pub(super) fn finish(&self, aborted: bool, success: bool) -> Result<(), &'static str> {
        if !self.confirmed {
            Err(CONTEXT)
        } else if !aborted && (!self.complete || !success) {
            Err(FAILED)
        } else {
            Ok(())
        }
    }
}

pub(super) enum Dispatch {
    Ready,
    Stopped,
    Cancelled,
    Failed(&'static str),
}

// A prompt can wait behind another turn while an external sign-in or the
// computer's work level changes. Check again at the actual send boundary.
pub(super) async fn dispatch(
    session: &LiveWorkSession,
    account: &Lease,
    stop: &mut mpsc::UnboundedReceiver<()>,
    interrupt: &mut mpsc::UnboundedReceiver<()>,
) -> Dispatch {
    tokio::select! {
        biased;
        _ = stop.recv() => Dispatch::Stopped,
        Some(()) = interrupt.recv() => {
            session.append_event("turn_end", json!({"status":"cancelled"}));
            session.set_status("idle", None);
            Dispatch::Cancelled
        }
        result = check(session, account) => match result {
            _ if !session.is_live() => Dispatch::Stopped,
            Ok(()) => Dispatch::Ready,
            Err(reason) => Dispatch::Failed(reason),
        }
    }
}

/// FreeHand status describes the default for **new** conversations. ACP load
/// reuses the saved route, so check that specific session before each prompt.
/// This reads no global configuration, credentials or conversation history.
#[cfg(unix)]
pub(crate) fn verify_freehand_route(
    home: &Path,
    cwd: &Path,
    sid: &str,
) -> Result<(), &'static str> {
    use std::fs::{self, OpenOptions};
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    fn verify(home: &Path, cwd: &Path, sid: &str) -> Option<()> {
        if !valid_acp_id(sid) || !home.is_absolute() || !cwd.is_absolute() {
            return None;
        }
        let owner = fs::symlink_metadata(home).ok()?;
        if !owner.is_dir() || owner.mode() & 0o077 != 0 {
            return None;
        }
        let sessions = home.join("sessions");
        let dir = sessions.join(sid);
        for p in [&sessions, &dir] {
            let m = fs::symlink_metadata(p).ok()?;
            if !m.is_dir() || m.uid() != owner.uid() || m.mode() & 0o022 != 0 {
                return None;
            }
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("config.json"))
            .ok()?;
        let m = file.metadata().ok()?;
        if !m.is_file()
            || m.uid() != owner.uid()
            || m.nlink() != 1
            || m.mode() & 0o022 != 0
            || m.len() > 32768
        {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(32769).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 32768 {
            return None;
        }
        let cfg: Value = serde_json::from_slice(&bytes).ok()?;
        let cwd = fs::canonicalize(cwd).ok()?;
        (cwd.is_dir()
            && cfg["workdir"].as_str().map(Path::new) == Some(cwd.as_path())
            && cfg["provider"] == "openai-responses"
            && matches!(
                cfg["api_base"].as_str(),
                Some("https://api.openai.com/v1" | "https://api.openai.com/v1/")
            )
            && matches!(cfg["auth"].as_str(), Some("chatgpt" | "auto"))
            && (cfg["api_key_env"].is_null() || cfg["api_key_env"] == "OPENAI_API_KEY")
            && cfg["gateway"].is_null()
            && cfg["accounts"].is_null())
        .then_some(())
    }
    verify(home, cwd, sid).ok_or(
        "FreeHand could not confirm the saved ChatGPT connection. Check the original session before retrying.",
    )
}

#[cfg(not(unix))]
pub(crate) fn verify_freehand_route(_: &Path, _: &Path, _: &str) -> Result<(), &'static str> {
    Err("Run Eva and FreeHand together on Linux, macOS or WSL.")
}
