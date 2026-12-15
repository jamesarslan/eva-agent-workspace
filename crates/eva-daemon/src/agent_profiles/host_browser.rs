//! Ask the installed CLI to use its own browser on the machine running Eva.
//! The CLI owns every URL, callback and prompt. Eva receives only its exit
//! status and then checks the exact profile with the normal status command.
use super::*;
use std::process::Stdio;
use tokio::process::{Child, ChildStdin};

pub(super) fn has_desktop() -> bool {
    cfg!(any(target_os = "macos", windows))
        || ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|k| std::env::var_os(k).is_some_and(|s| !s.is_empty()))
}

pub(super) fn supports(agent: &str) -> bool {
    matches!(agent, "omp" | "claude") || (cfg!(unix) && agent == "freehand")
}

pub(super) fn eligible(row: &Row) -> bool {
    supports(&row.agent)
        && !row.existing
        && row.fingerprint.is_none()
        && matches!(row.state.as_str(), "saved" | "sign_in" | "omp_no_oauth")
        && native::matches_profile(&row.id, &row.agent, row.profile.as_deref())
}

pub(super) struct Login {
    child: Child,
    // Keep an empty pipe open for readline until the browser callback.
    // Never inherit a terminal or supply answers to CLI prompts.
    _input: Option<ChildStdin>,
}

impl Login {
    pub(super) fn launch(db: &EvaDb, row: &Row, bin: &Path) -> Result<Self> {
        if !eligible(row) {
            return Err(INVALID);
        }
        let mut cmd = native::login_command(
            bin,
            &db.data_dir(),
            &row.id,
            &row.agent,
            row.profile.as_deref(),
            false,
        )?;
        if row.agent == "omp" {
            // OMP's interactive provider picker needs a terminal. The
            // browser shortcut only offers its named ChatGPT provider.
            cmd.arg("openai-codex");
        }
        let mut child = tokio::process::Command::from(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| LOGIN_FAILED)?;
        let input = child.stdin.take();
        Ok(Self {
            child,
            _input: input,
        })
    }

    pub(super) async fn finish(&mut self, db: &EvaDb, row: &Row, bin: &Path) -> Result<Identity> {
        if !self.child.wait().await.is_ok_and(|s| s.success()) {
            return Err(LOGIN_FAILED);
        }
        let identity = status::probe(db, row, bin).await?;
        if row.agent == "omp" && identity.provider != "openai-codex" {
            return Err(OMP_UNVERIFIED);
        }
        Ok(identity)
    }
}
