//! Change the primary model inside an unpinned OMP conversation. The session owns
//! the override, so starting a second session still uses the project's preset.
use super::*;
use crate::local::omp_work::valid_model_selector;

const UNAVAILABLE: &str = "OMP could not confirm the available models. Try again.";
const UNVERIFIED: &str =
    "OMP could not confirm the new model. The session stopped before sending a prompt.";
const MISMATCH: &str =
    "OMP did not confirm the selected model. No prompt was sent. Check the preset in Models.";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Primary {
    pub(super) selector: String,
    #[serde(default)]
    pub(super) effort: String,
}

fn effort_level(s: &str) -> bool {
    matches!(s, "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "auto" | "persistent")
}

impl Primary {
    pub(super) fn saved(row: &WorkSession) -> Result<Self, WorkSessionError> {
        if !valid_model_selector(&row.model_override)
            || !(row.model_effort.is_empty() || effort_level(&row.model_effort))
        {
            return Err(WorkSessionError::conflict("model_unavailable", UNAVAILABLE));
        }
        Ok(Self { selector: row.model_override.clone(), effort: row.model_effort.clone() })
    }

    pub(super) fn argument(&self) -> String {
        if self.effort.is_empty() { self.selector.clone() }
        else { format!("{}:{}", self.selector, self.effort) }
    }

    fn accepts(&self, state: &Value) -> bool {
        selector(&state["model"]).as_ref() == Some(&self.selector)
            && (self.effort.is_empty() || state["thinkingLevel"].as_str() == Some(&self.effort))
    }

    fn validate(&self, caps: &eva_local::presets::OmpCapabilities) -> Result<(), &'static str> {
        let model = caps.models.iter().find(|m| m.selector == self.selector)
            .filter(|_| valid_model_selector(&self.selector)).ok_or("Choose a model listed in OMP.")?;
        if !self.effort.is_empty() && (!effort_level(&self.effort) || !model.thinking.contains(&self.effort)
            || caps.models.iter().any(|m| m.selector == self.argument())) {
            return Err("Choose a supported thinking level for this model.");
        }
        Ok(())
    }
}

pub(super) fn verify(live: &LiveWorkSession, state: Option<&Value>) -> Result<(), &'static str> {
    let inner = live.inner.lock().map_err(|_| MISMATCH)?;
    if let Some(expected) = &inner.expected_omp_model {
        let state = state.ok_or(MISMATCH)?;
        if !expected.accepts(state) {
            return Err(MISMATCH);
        }
    }
    Ok(())
}

pub(super) async fn before_prompt(
    live: &LiveWorkSession,
    client: &OmpRpcClient,
) -> Result<(), &'static str> {
    if live.inner.lock().map_err(|_| MISMATCH)?.expected_omp_model.is_none() {
        return Ok(());
    }
    let state = client.get_state().await.map_err(|_| MISMATCH)?;
    verify(live, Some(&state))
}

// Keep the full model id, including the vendor path and variant of OpenRouter models.
pub(super) fn selector(model: &Value) -> Option<String> {
    let provider = model["provider"].as_str()?;
    let id = model["id"].as_str()?;
    let key = format!("{provider}/{id}");
    (!provider.contains('/') && !id.is_empty() && valid_model_selector(&key)).then_some(key)
}

async fn available(client: &OmpRpcClient) -> Result<Vec<String>, &'static str> {
    let data = client
        .get_available_models()
        .await
        .map_err(|_| UNAVAILABLE)?;
    let mut models: Vec<_> = data["models"]
        .as_array()
        .ok_or(UNAVAILABLE)?
        .iter()
        .filter_map(selector)
        .collect();
    models.sort_unstable();
    models.dedup();
    Ok(models)
}

async fn current(client: &OmpRpcClient, live: &LiveWorkSession) -> Option<Primary> {
    let state = client.get_state().await.ok()?;
    let inner = live.inner.lock().ok()?;
    if state["sessionId"].as_str()? != inner.harness_session_id.as_deref()? {
        return None;
    }
    let effort = state["thinkingLevel"].as_str().filter(|s| effort_level(s)).unwrap_or_default();
    Some(Primary { selector: selector(&state["model"])?, effort: effort.to_owned() })
}

async fn apply(client: &OmpRpcClient, live: &LiveWorkSession, target: &Primary) -> Option<Primary> {
    let (provider, id) = target.selector.split_once('/')?;
    // A timeout can race a successful change. Always read back the actual selection.
    let _ = client.set_model(provider, id, Some(&target.effort), None).await;
    current(client, live).await
}

impl WorkSessionManager {
    /// Resolve explicit choices before creating a worktree or recording a session.
    /// An existing in-session change takes precedence when a conversation resumes.
    pub(super) async fn omp_target(
        &self,
        harness: &str,
        account: &str,
        preset: &str,
        primary: Option<&Primary>,
    ) -> Result<Option<Primary>, WorkSessionError> {
        if harness != "omp" || !account.is_empty() {
            return Ok(None);
        }
        let default = preset.is_empty() || preset.eq_ignore_ascii_case("default");
        if default && primary.is_none() {
            return Ok(None);
        }
        let unavailable = |reason| WorkSessionError::conflict("preset_unavailable", reason);
        let bin = self.harness_bin(&BinEnv::from_process(), "omp")
            .ok_or_else(|| unavailable("Install OMP on this computer."))?;
        let discover = move || crate::local::omp_work::catalog(&bin);
        #[cfg(test)]
        let discover = {
            let injected = self.test_omp_catalog.get().cloned();
            move || injected.unwrap_or_else(discover)
        };
        let caps = tokio::task::spawn_blocking(discover).await.map_err(|_| unavailable(UNAVAILABLE))?;
        // Even a custom main model cannot make an unavailable preset usable.
        let base = if default { None } else {
            let (argument, selector) = crate::local::omp_work::checked_selection(preset, &caps)
                .map_err(unavailable)?;
            let effort = argument.strip_prefix(selector).and_then(|s| s.strip_prefix(':'))
                .unwrap_or_default().to_ascii_lowercase();
            Some(Primary { selector: selector.to_owned(), effort })
        };
        if let Some(primary) = primary {
            primary.validate(&caps).map_err(unavailable)?;
            return Ok(Some(primary.clone()));
        }
        Ok(base)
    }

    pub(super) async fn restore_live_model(
        live: &LiveWorkSession,
        client: &OmpRpcClient,
        row: &WorkSession,
    ) -> Result<(), &'static str> {
        let target = Primary::saved(row).map_err(|_| UNAVAILABLE)?;
        let (provider, id) = target.selector.split_once('/').ok_or(UNAVAILABLE)?;
        if !available(client).await?.contains(&target.selector) { return Err(UNAVAILABLE); }
        let _ = client.set_model(provider, id, Some(&target.effort), None).await;
        let state = client.get_state().await.map_err(|_| UNAVAILABLE)?;
        if !target.accepts(&state) || state["sessionId"].as_str() != live.inner.lock()
            .map_err(|_| UNAVAILABLE)?.harness_session_id.as_deref() {
            return Err(
                "The session's model could not be restored. Check OMP or start a new session.",
            );
        }
        Ok(())
    }

    pub(crate) async fn session_model(
        &self,
        actor: &str,
        id: &str,
        change: Option<(&str, &str)>,
    ) -> Result<Value, WorkSessionError> {
        let mut menu = self.session_primary(actor, id, change, None).await?;
        // Keep the original /model schema for clients that didn't request effort.
        if let Some(obj) = menu.as_object_mut() {
            obj.remove("effort");
        }
        Ok(menu)
    }

    pub(crate) async fn session_primary(
        &self,
        actor: &str,
        id: &str,
        change: Option<(&str, &str)>,
        thinking: Option<(&str, &str)>,
    ) -> Result<Value, WorkSessionError> {
        let unavailable = |reason| WorkSessionError::conflict("model_unavailable", reason);
        let live = self
            .live_handle(id)
            .ok_or_else(|| unavailable("Resume this session first."))?;
        if live.harness != HarnessKind::Omp || !live.model_connection.is_empty() {
            return Err(unavailable(
                "Start a new session to change agents or pinned accounts.",
            ));
        }
        // Serialize the entire read/compare/change/verify sequence with prompt delivery.
        let driver = live.driver.lock().await;
        let Some(DriverControl::Omp(client)) = driver.as_ref() else {
            return Err(unavailable("Wait for OMP to start."));
        };
        let idle = || {
            let g = live.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.status == "idle"
                && !g.running_turn
                && g.queue.is_empty()
                && g.pending_questions.is_empty()
                && g.pending_approvals.is_empty()
        };
        if !idle() {
            return Err(unavailable(
                "Wait for the current turn and queue to finish.",
            ));
        }
        let models = available(client).await.map_err(unavailable)?;
        let before = current(client, &live)
            .await
            .ok_or_else(|| unavailable(UNAVAILABLE))?;
        if live.preset_tools.get().is_some() && live.inner.lock().ok()
            .and_then(|inner| inner.expected_omp_model.clone()).is_none_or(|pin| pin.selector != before.selector) {
            return Err(unavailable("The model for this tool list changed. Start a new session."));
        }
        let Some((expected, target)) = change else {
            let mut menu = json!({"current": before.selector, "models": models, "effort": before.effort});
            if live.preset_tools.get().is_some() {
                menu["tools_pinned"] = json!(true);
                menu["models"] = json!([before.selector]);
            }
            return Ok(menu);
        };
        if live.preset_tools.get().is_some() && target != before.selector {
            return Err(unavailable("Start a new session to share these tools with a different model."));
        }
        if before.selector != expected || thinking.is_some_and(|(level, _)| before.effort != level) || !idle() {
            return Err(unavailable(
                "The session changed. Check the current model and try again.",
            ));
        }
        if !models.iter().any(|m| m == target) {
            return Err(unavailable("Choose a model available in this OMP session."));
        }
        let selected = Primary {
            selector: target.to_owned(),
            effort: thinking.map(|(_, level)| level).unwrap_or_default().to_owned(),
        };
        if !selected.effort.is_empty() {
            // Validate against OMP's catalog, including exact ids that contain colons.
            self.omp_target("omp", "", "default", Some(&selected)).await?;
        }
        if before.selector != target || (!selected.effort.is_empty() && selected.effort != before.effort) {
            if !idle() {
                return Err(unavailable("Wait for the current turn and queue to finish."));
            }
            let after = apply(client, &live, &selected).await;
            if after.as_ref() == Some(&before) {
                return Err(unavailable(
                    "OMP kept the previous model and thinking level. Choose another option.",
                ));
            }
            let saved = after.as_ref().is_some_and(|actual| actual.selector == target &&
                (selected.effort.is_empty() || selected.effort == actual.effort))
                && self.db.open_conn().ok().is_some_and(|db| {
                    db.execute(
                        "UPDATE work_sessions SET model_override = ?1, model_effort = ?2 WHERE id = ?3 AND status = 'idle'",
                        params![target, selected.effort, id],
                    ).ok() == Some(1)
                });
            if !saved {
                // Never send the next draft to an unknown provider.
                client.kill().await;
                live.mark_failed(UNVERIFIED, None, &[]);
                self.remove_live(&live);
                return Err(unavailable(UNVERIFIED));
            }
            if let Ok(mut inner) = live.inner.lock() {
                inner.note_actor(actor);
                inner.expected_omp_model = Some(selected.clone());
                inner.session_allows.clear();
            }
            live.append_event("status", json!({"state":"model_selected", "model":target, "effort":selected.effort}));
            self.db
                .append_audit(actor, "work_session_model", &format!("session={id}"));
            return Ok(json!({"current": target, "effort": after.map(|p| p.effort)}));
        }
        Ok(json!({"current": target, "effort": before.effort}))
    }
}
