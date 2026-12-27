//! Change the primary model inside an unpinned OMP conversation. The session owns
//! the override, so starting a second session still uses the project's preset.
use super::*;
use crate::local::omp_work::valid_model_selector;

const UNAVAILABLE: &str = "OMP could not confirm the available models. Try again.";
const UNVERIFIED: &str =
    "OMP could not confirm the new model. The session stopped before sending a prompt.";
/// Error code for a stopped session that needs another model before it can go on.
pub(crate) const MODEL_MISSING: &str = "omp_model_missing";
const MISMATCH: &str =
    "OMP did not confirm the selected model. No prompt was sent. Check the preset in Models.";
/// Plugin tools were reviewed for one model, so a session with them never goes on with another.
const TOOLS_MOVED: &str =
    "OMP moved this session to another model after errors. Its plugin tools were approved for the first model only, so no prompt was sent. Start a new session.";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Primary {
    pub(super) selector: String,
    #[serde(default)]
    pub(super) effort: String,
}

/// The thinking level the session is set to. With "auto" OMP reports the level it picked for the
/// last reply as `thinkingLevel` and the setting itself as `configuredThinkingLevel`.
fn thinking_level(state: &Value) -> Option<&str> {
    state["configuredThinkingLevel"].as_str().or_else(|| state["thinkingLevel"].as_str())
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
            && (self.effort.is_empty() || thinking_level(state) == Some(&self.effort))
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
        let current = selector(&state["model"]);
        let replaced = !expected.accepts(state)
            && current.is_some_and(|model| inner.omp_fallbacks.iter().any(|to| names_model(to, &model)));
        if replaced && live.preset_tools.get().is_some() {
            return Err(TOOLS_MOVED);
        }
        if !replaced && !expected.accepts(state) {
            return Err(MISMATCH);
        }
    }
    Ok(())
}

/// OMP adds a thinking level to the name of a model it moves to.
fn names_model(to: &str, model: &str) -> bool {
    to.strip_prefix(model).is_some_and(|rest| rest.is_empty() || rest.strip_prefix(':').is_some_and(effort_level))
}

/// OMP says it went on with another model, as the person's own OMP settings tell it to. This can
/// be about a helper or an adviser. Returns the session's own model when it is the one that moved.
pub(super) async fn note_fallback(live: &LiveWorkSession, client: &OmpRpcClient, to: &str) -> Option<String> {
    if let Ok(mut inner) = live.inner.lock() {
        inner.omp_fallbacks.insert(to.chars().take(200).collect());
    }
    let model = selector(&client.get_state().await.ok()?["model"])?;
    names_model(to, &model).then_some(model)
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

/// Remember what OMP says it uses now.
pub(super) fn note(live: &LiveWorkSession, state: &Value) {
    if let Some(model) = selector(&state["model"]) {
        live.note_model(&model, thinking_level(state).filter(|s| effort_level(s)).unwrap_or_default());
    }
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
    let effort = thinking_level(&state).filter(|s| effort_level(s)).unwrap_or_default();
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
        let caps = self.omp_catalog().await.map_err(unavailable)?;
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

    /// The model a stopped session starts with again, when it is not one changed in the session.
    pub(super) async fn resume_target(&self, row: &WorkSession) -> Result<Option<Primary>, WorkSessionError> {
        use crate::local::omp_work::MODEL_UNLISTED;
        self.omp_target(&row.harness, &row.model_connection, &row.preset, None).await.map_err(|error| {
            let WorkSessionError::Conflict { message, .. } = &error else { return error };
            let text = if message == MODEL_UNLISTED {
                Some(crate::omp_rpc::model_gone(&row.preset))
            } else {
                crate::omp_rpc::preset_gone(&row.preset, message)
            };
            text.map(|text| WorkSessionError::conflict(MODEL_MISSING, text)).unwrap_or(error)
        })
    }

    /// Whether OMP's settings can be read and no longer hold this preset. OMP refuses to start
    /// with a name it does not know, even next to a model of its own.
    pub(super) async fn preset_removed(&self, preset: &str) -> bool {
        if !crate::local::omp_work::valid_name(preset) {
            return false;
        }
        let caps = self.omp_catalog().await;
        caps.is_ok_and(|caps| caps.installed && caps.config_found && !caps.presets.iter().any(|p| p.name == preset))
    }

    async fn omp_catalog(&self) -> Result<eva_local::presets::OmpCapabilities, &'static str> {
        let bin = self.harness_bin(&BinEnv::from_process(), "omp").ok_or("Install OMP on this computer.")?;
        let discover = move || crate::local::omp_work::catalog(&bin);
        #[cfg(test)]
        let discover = {
            let injected = self.test_omp_catalog.get().cloned();
            move || injected.unwrap_or_else(discover)
        };
        tokio::task::spawn_blocking(discover).await.map_err(|_| UNAVAILABLE)
    }

    /// Check the model a person picked for a stopped session. The preset keeps its other roles.
    pub(super) async fn resume_choice(&self, row: &WorkSession, choice: &Primary) -> Result<Option<Primary>, WorkSessionError> {
        if row.harness != "omp" || !row.model_connection.is_empty() {
            return Err(WorkSessionError::conflict(
                "model_unavailable",
                "This session keeps its model account. Start a new session to change it.",
            ));
        }
        self.omp_target("omp", "", "default", Some(choice)).await
    }

    pub(super) async fn restore_live_model(
        live: &LiveWorkSession,
        client: &OmpRpcClient,
        row: &WorkSession,
    ) -> Result<(), String> {
        let target = Primary::saved(row).map_err(|_| UNAVAILABLE)?;
        let (provider, id) = target.selector.split_once('/').ok_or(UNAVAILABLE)?;
        if !available(client).await?.contains(&target.selector) {
            return Err(crate::omp_rpc::model_gone(&target.selector));
        }
        let _ = client.set_model(provider, id, Some(&target.effort), None).await;
        let state = client.get_state().await.map_err(|_| UNAVAILABLE)?;
        if !target.accepts(&state) || state["sessionId"].as_str() != live.inner.lock()
            .map_err(|_| UNAVAILABLE)?.harness_session_id.as_deref() {
            return Err(
                "The session's model could not be restored. Check OMP or start a new session.".into(),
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
                && !g.has_waiting()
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
                live.wrote(&mut inner, actor);
                inner.expected_omp_model = Some(selected.clone());
                inner.omp_fallbacks.clear();
                inner.clear_grants();
            }
            live.append_event("status", json!({"state":"model_selected", "model":target, "effort":selected.effort}));
            self.db
                .append_audit(actor, "work_session_model", &format!("session={id}"));
            let effort = after.map(|p| p.effort).unwrap_or_default();
            live.note_model(target, &effort);
            return Ok(json!({"current": target, "effort": effort}));
        }
        Ok(json!({"current": target, "effort": before.effort}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_thinking_matches_the_setting_and_not_the_level_omp_picked() {
        let mut state = json!({
            "model":{"provider":"openrouter", "id":"demo/new"},
            "thinkingLevel":"high", "configuredThinkingLevel":"auto"
        });
        let wants = |effort: &str| Primary { selector: "openrouter/demo/new".into(), effort: effort.into() };
        assert!(wants("auto").accepts(&state) && wants("").accepts(&state));
        assert!(!wants("high").accepts(&state));
        state["configuredThinkingLevel"] = Value::Null;
        assert!(wants("high").accepts(&state) && !wants("auto").accepts(&state));
    }
}
