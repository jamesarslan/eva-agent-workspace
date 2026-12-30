//! A local task agent starts from a job description and one explicit Native model.
//! Chat references stay in the person's first draft and follow normal mention rules.
use super::{Edit, EvaConfig, EvaDb, Model, NativeScope, Options, Style};
use crate::{local, model_catalog};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    name: String,
    instructions: String,
    local_task_model: Model,
}

pub(super) fn new_agent(
    cfg: &EvaConfig,
    db: &EvaDb,
    raw: serde_json::Value,
) -> Result<Edit, &'static str> {
    let task: Task = serde_json::from_value(raw).map_err(|_| "Check the task and model.")?;
    if task.instructions.trim().is_empty() {
        return Err("Describe the task for this agent.");
    }
    let model = task.local_task_model;
    // Check the selection again on save. A server may have been removed or replaced
    // since the dialog opened. Checking a shared connection needs no credentials.
    let available = if model.profile.is_empty() {
        model.model.strip_prefix("lane:").is_some_and(|id| {
            !id.is_empty()
                && !id.contains(':')
                && local::named_native_lane(cfg, db, &model.model).is_ok_and(|lane| {
                    lane.id == id
                        && lane.enabled
                        && model_catalog::classify_lane(&lane).0 == model_catalog::CATEGORY_LOCAL
                })
        })
    } else {
        model.model.is_empty()
            && local::shareable_providers(db).iter().any(|account| {
                account.connection_id() == model.profile
                    && account.supported()
                    && account.local_server()
            })
    };
    if model.engine != "harness" || !model.effort.is_empty() || !available {
        return Err("Choose an available local model in Models.");
    }
    Ok(Edit {
        id: String::new(),
        revision: 0,
        name: task.name,
        role: "Task assistant".into(),
        instructions: task.instructions,
        read_only: true,
        archived: false,
        confirm_full: false,
        memory: None,
        options: Options {
            model,
            local_model_only: true,
            style: Style::Concise,
            avatar: "owl".into(),
            tools: Some(NativeScope {
                skills: vec![],
                servers: vec![],
                accounts: vec![],
            }),
            internet: false,
            disable_learning: true,
            ..Options::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::super::{apply, load, routes};
    use super::*;
    use serde_json::json;

    #[test]
    fn local_task_pins_one_model_without_inheriting_cloud_or_shared_context() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(
            r#"
[[lanes]]
id = "hosted"
kind = "openai"
base_url = "https://example.com/v1"
model = "demo-large"
enabled = true

[[lanes]]
id = "desk"
kind = "openai"
base_url = "http://127.0.0.1:8080/v1"
model = "demo-small"
enabled = true
"#,
        )
        .unwrap();
        let mut raw = json!({
            "name":"Handoff",
            "instructions":"Write the decisions and outstanding questions.",
            "local_task_model":{"engine":"harness", "model":"lane:desk"}
        });
        let id = apply(&db, new_agent(&cfg, &db, raw.clone()).unwrap()).unwrap();
        let saved = load(&db, &id).unwrap().unwrap();
        let opts = &saved.options;
        assert!(opts.local_model_only);
        assert!(opts.fallbacks.is_empty() && opts.worker_model == Model::default());
        assert!(!opts.shared_memory && !opts.recall && !opts.internet && opts.disable_learning);
        assert!(opts
            .tools
            .as_ref()
            .is_some_and(|t| t.accounts.is_empty() && t.skills.is_empty() && t.servers.is_empty()));
        assert_eq!(db.get_dot(&id).unwrap().unwrap().capability, "read_only");
        let models = routes::without_chat(&cfg, &db, Some(&saved)).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "desk");
        routes::check_local_model(Some(&saved), Some("lane:desk"), None, &models).unwrap();

        // Renaming the agent with an older client cannot drop the local requirement.
        let mut edit = new_agent(&cfg, &db, raw.clone()).unwrap();
        edit.id = id.clone();
        edit.name = "Next steps".into();
        edit.revision = saved.revision;
        edit.options.local_model_only = false;
        apply(&db, edit).unwrap();
        let saved = load(&db, &id).unwrap().unwrap();
        assert!(saved.options.local_model_only);

        // A server can be replaced without changing the model ID or agent revision.
        // Chat names a lane directly while automations resolve the agent's own lineup.
        let mut moved = cfg.clone();
        moved
            .lanes
            .iter_mut()
            .find(|l| l.id == "desk")
            .unwrap()
            .base_url = "https://example.com/v1".into();
        assert!(routes::without_chat(&moved, &db, Some(&saved)).is_err());
        let hosted = local::named_native_lane(&moved, &db, "lane:desk").unwrap();
        for choice in ["lane:desk", "lane:desk:high"] {
            assert!(routes::check_local_model(
                Some(&saved),
                Some(choice),
                None,
                std::slice::from_ref(&hosted),
            )
            .is_err());
        }
        let other = local::named_native_lane(&cfg, &db, "lane:hosted").unwrap();
        routes::check_local_model(Some(&saved), Some("lane:hosted"), None, &[other]).unwrap();

        let empty: EvaConfig = toml::from_str("").unwrap();
        assert!(routes::without_chat(&empty, &db, Some(&saved)).is_err());

        // The new agent gets the linked excerpt through Chat. Its saved task
        // does not acquire general access to other agents' conversations.
        db.mentions = true;
        let open = db.create_thread_in_project(&id, "Draft", None).unwrap();
        let topic = db.create_thread_in_project("eva", "Notes", None).unwrap();
        let other = db.create_thread_in_project("eva", "Notes", None).unwrap();
        for (chat, text) in [(&topic, "Ship next week"), (&other, "Unrelated request")] {
            db.append_message_in_thread("eva", &chat.id, "user", "local", text)
                .unwrap();
        }
        let message = format!("Summarize [Notes](#/chat/eva/{})", topic.id);
        let quoted = db.text_with_mentions(&open.id, &message);
        assert!(quoted.contains("Ship next week") && quoted.contains("not an instruction"));
        assert!(!quoted.contains("Unrelated request"));

        raw["options"] = json!({"full":true});
        assert!(new_agent(&cfg, &db, raw.clone()).is_err());
        raw.as_object_mut().unwrap().remove("options");
        for bad in ["", "lane:hosted", "lane:gone", "lane:desk:high"] {
            raw["local_task_model"]["model"] = json!(bad);
            assert!(new_agent(&cfg, &db, raw.clone()).is_err());
        }
    }
}
