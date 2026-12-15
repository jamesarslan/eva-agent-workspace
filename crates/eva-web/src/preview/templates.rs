//! Only preview state and compiled-in templates are visible here. No user folders or workers.

use super::{percent_decode, query_param, PreviewScenario, PreviewState, ServerContext};
use eva_templates::{
    bundled_templates, evaluate_needs, fill_preview, parse_and_validate, personal::TemplateDraft,
    EnvironmentCheck, Template, TemplateError, TemplateKind, TemplateLevel,
};
use serde_json::{json, Value};
use std::sync::LazyLock;

// Keep older preview links working alongside all real templates, including fix-failing-test.
const PREVIEW_ONLY: &[&str] = &[
    r#"id = "explain-topic"
title = "Explain a topic plainly"
description = "Break a concept down in plain words with one small example."
level = "chat"
kind = "chat"
words = "Explain {topic} in plain words with one small example."
[[blanks]]
name = "topic"
question = "What topic do you want explained?""#,
    r#"id = "summarize-notes"
title = "Summarize meeting notes"
description = "Turn rough notes into key decisions and clear next steps."
level = "chat"
kind = "chat"
words = "Summarize these notes in a {tone} tone and list the next steps:\n\n{notes}"
[[blanks]]
name = "notes"
question = "Paste the notes to summarize"
[[blanks]]
name = "tone"
question = "Preferred tone"
default = "plain and brief""#,
    r#"id = "daily-digest"
title = "Daily project digest"
description = "Collect recent changes and open tasks into a short morning brief."
level = "work"
kind = "work"
words = "Prepare a short daily digest focused on {focus}."
needs.tool_model = true
[[blanks]]
name = "focus"
question = "Which project or area should the digest cover?""#,
    r#"id = "inbox-triage"
title = "Inbox triage helper"
description = "Sort recent messages into urgent replies, reading, and archive."
level = "work"
kind = "work"
words = "Triage unread messages in {mailbox} and group them by urgency."
needs.plugins = ["mail-bridge"]
needs.tool_model = true
[[blanks]]
name = "mailbox"
question = "Which mailbox should be checked?"
default = "Primary""#,
    r#"id = "release-check"
title = "Release readiness check"
description = "Verify changelog entries, version bumps, and tests before tagging a release."
level = "build"
kind = "factory"
words = "Run the release checklist for version {version} and report any blockers."
needs.code_folder = true
needs.factory = true
needs.tool_model = true
[[blanks]]
name = "version"
question = "Target release version""#,
];

static GALLERY: LazyLock<Vec<Template>> = LazyLock::new(|| {
    let mut gallery = bundled_templates();
    for raw in PREVIEW_ONLY {
        let demo = parse_and_validate(raw).expect("valid preview template");
        if !gallery.iter().any(|t| t.id == demo.id) {
            gallery.push(demo);
        }
    }
    gallery
});

struct PreviewEnv<'a> {
    state: &'a PreviewState,
    scenario: PreviewScenario,
}

#[derive(Default)]
pub(super) struct PersonalGallery {
    records: std::collections::BTreeMap<String, (Template, String)>,
    last: u64,
}

fn changed() -> Reply {
    (
        "409 Conflict",
        json!({"code":"template_changed","error":"This template changed. Reopen it before making another change."}),
    )
}

fn missing() -> Reply {
    (
        "404 Not Found",
        json!({"code":"not_found","error":"This template is no longer available."}),
    )
}

impl PersonalGallery {
    fn find(&self, id: &str) -> Option<(&Template, &str)> {
        self.records
            .get(id)
            .map(|(t, r)| (t, r.as_str()))
            .or_else(|| GALLERY.iter().find(|t| t.id == id).map(|t| (t, "built-in")))
    }

    fn save(&mut self, editing: Option<String>, body: &[u8]) -> Reply {
        let Ok(draft) = serde_json::from_slice::<TemplateDraft>(body) else {
            return bad_request("Check the fields and try again.");
        };
        if editing.is_some() && draft.copy_from.is_some() {
            return bad_request("Choose either a copy or an edit.");
        }
        let source = if let Some(key) = editing.as_ref().or(draft.copy_from.as_ref()) {
            let Some((original, saved)) = self.find(key) else {
                return missing();
            };
            if draft.revision.as_deref() != Some(saved)
                || editing.is_some() && !self.records.contains_key(key)
            {
                return changed();
            }
            Some(original)
        } else if draft.revision.is_some() {
            return changed();
        } else {
            None
        };
        let next = self.last + 1;
        let id = editing.unwrap_or_else(|| format!("my-{next:016x}"));
        let t = match draft.prepare(&id, source) {
            Ok(t) => t,
            Err(message) => return bad_request(message),
        };
        let fields = format!("{}\n{}\n{}", t.title, t.description, t.words);
        if fields.contains(":L$$")
            || fields.split_whitespace().any(|w| {
                ["sk-", "ghp_", "github_pat_", "password=", "access_token="]
                    .iter()
                    .any(|p| w.starts_with(p))
            })
        {
            return bad_request("Remove secrets and protected placeholders before saving.");
        }
        self.last = next;
        let revision = next.to_string();
        self.records.insert(id.clone(), (t, revision.clone()));
        ("200 OK", json!({"id":id,"revision":revision}))
    }

    fn delete(&mut self, id: &str, body: &[u8]) -> Reply {
        let Ok(data) = serde_json::from_slice::<Value>(body) else {
            return bad_request("Expected a revision.");
        };
        let Some((_, saved)) = self.find(id) else {
            return missing();
        };
        if !self.records.contains_key(id) || data["revision"] != saved {
            return changed();
        }
        self.records.remove(id);
        ("200 OK", json!({"ok":true,"id":id}))
    }
}

impl EnvironmentCheck for PreviewEnv<'_> {
    fn is_pack_ready(&self, id: &str) -> bool {
        self.state
            .pack_states
            .get(id)
            .is_some_and(|p| p["state"] == "ready")
    }

    fn is_plugin_on(&self, id: &str) -> bool {
        self.state
            .plugin_accounts
            .iter()
            .any(|a| a["service"] == id && a["ready"] == true)
    }

    fn has_code_folder(&self) -> bool {
        self.scenario != PreviewScenario::NothingSetUp || !self.factory_names().is_empty()
    }

    fn factory_names(&self) -> Vec<String> {
        self.state
            .factories
            .iter()
            .filter(|f| f["source"] != "remote")
            .filter_map(|f| f["name"].as_str().map(str::to_owned))
            .collect()
    }

    fn has_tool_model(&self) -> bool {
        matches!(
            self.scenario,
            PreviewScenario::Default | PreviewScenario::AllDone
        ) || self.is_pack_ready("coding-helper")
    }
}

fn item(t: &Template, env: &PreviewEnv<'_>, detail: bool) -> Value {
    let personal = env.state.personal_templates.records.get(&t.id);
    let status = evaluate_needs(&t.needs, env);
    let missing: Vec<_> = status.iter().filter(|n| !n.met).collect();
    let inputs: Vec<_> = t
        .blanks
        .iter()
        .map(|b| {
            let mut input =
                json!({"name": b.name, "question": b.question, "required": b.default.is_none()});
            if let Some(value) = &b.default {
                input["default"] = json!(value);
            }
            input
        })
        .collect();
    let mut data = json!({
        "id": t.id, "title": t.title, "summary": t.description, "kind": t.kind, "level": t.level,
        "source": if personal.is_some() { "user" } else { "built_in" }, "overrides_built_in": false, "inputs": inputs,
        "needs": t.needs, "needs_status": status, "ready": missing.is_empty()
    });
    if detail {
        data["editable"] = json!(personal.is_some());
        data["revision"] = json!(personal.map_or("built-in", |(_, r)| r.as_str()));
        data["action"] = json!(t.effective_action());
        data["prompt"] = json!(t.words);
        data["body"] = json!(t.words);
        data["missing_needs"] = json!(missing);
    }
    data
}

type Reply = (&'static str, Value);

fn bad_request(message: &str) -> Reply {
    (
        "400 Bad Request",
        json!({"code": "invalid_request", "error": message}),
    )
}

fn list(env: &PreviewEnv<'_>, query: &str) -> Reply {
    let kind = match query_param(query, "kind")
        .map(|s| s.parse::<TemplateKind>())
        .transpose()
    {
        Ok(kind) => kind,
        Err(error) => return bad_request(&error),
    };
    let level = match query_param(query, "level")
        .map(|s| s.parse::<TemplateLevel>())
        .transpose()
    {
        Ok(level) => level,
        Err(error) => return bad_request(&error),
    };
    let ready = match query_param(query, "ready").as_deref() {
        None => None,
        Some("true" | "1") => Some(true),
        Some("false" | "0") => Some(false),
        Some(_) => return bad_request("Use true or false for ready."),
    };
    let items: Vec<_> = GALLERY
        .iter()
        .chain(
            env.state
                .personal_templates
                .records
                .values()
                .map(|(t, _)| t),
        )
        .filter(|t| kind.is_none_or(|k| t.kind == k) && level.is_none_or(|l| t.level == l))
        .map(|t| item(t, env, false))
        .filter(|t| ready.is_none_or(|r| t["ready"] == r))
        .collect();
    ("200 OK", json!({"templates": items}))
}

fn render(t: &Template, env: &PreviewEnv<'_>, body: &[u8]) -> Reply {
    let Ok(mut request) = serde_json::from_slice::<Value>(body) else {
        return bad_request("Expected a JSON request.");
    };
    if let Some(revision) = request.get("revision") {
        if env
            .state
            .personal_templates
            .find(&t.id)
            .is_none_or(|(_, r)| revision != r)
        {
            return changed();
        }
    }
    let values = match request.get_mut("values") {
        None => Default::default(),
        Some(raw) => match serde_json::from_value(raw.take()) {
            Ok(values) => values,
            Err(_) => return bad_request("Template values must be text."),
        },
    };
    match fill_preview(t, &values) {
        Ok(filled) => {
            let status = evaluate_needs(&t.needs, env);
            let missing: Vec<_> = status.iter().filter(|n| !n.met).collect();
            (
                "200 OK",
                json!({
                    "id": t.id, "title": t.title, "kind": t.kind, "level": t.level,
                    "rendered": filled.words, "missing_inputs": [],
                    "needs_status": status, "missing_needs": missing, "ready": missing.is_empty()
                }),
            )
        }
        Err(TemplateError::MissingBlanks(missing)) => (
            "400 Bad Request",
            json!({
                "error": format!("Missing required input(s): {}", missing.join(", ")),
                "code": "missing_inputs", "id": t.id, "missing_inputs": missing,
            }),
        ),
        Err(error) => bad_request(&error.to_string()),
    }
}

pub(super) fn response(
    ctx: &ServerContext,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
) -> Reply {
    let mut state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let rest = path
        .strip_prefix("/api/local/templates/")
        .unwrap_or_default();
    if method == "POST" && path == "/api/local/templates" {
        return state.personal_templates.save(None, body);
    }
    if !rest.is_empty() && !rest.contains('/') {
        if method == "PUT" {
            return state
                .personal_templates
                .save(Some(percent_decode(rest)), body);
        }
        if method == "DELETE" {
            return state.personal_templates.delete(&percent_decode(rest), body);
        }
    }
    let env = PreviewEnv {
        state: &state,
        scenario: ctx.scenario,
    };
    let get = matches!(method, "GET" | "HEAD");
    if get && path == "/api/local/templates" {
        return list(&env, query);
    }
    let raw = match (method, rest.strip_suffix("/render")) {
        ("POST", Some(id)) => id,
        (_, None) if get => rest,
        _ => {
            return (
                "405 Method Not Allowed",
                json!({"error": "Method not allowed"}),
            )
        }
    };
    let id = percent_decode(raw);
    let Some((t, _)) = state.personal_templates.find(&id) else {
        return missing();
    };
    if get {
        ("200 OK", item(t, &env, true))
    } else {
        render(t, &env, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::{
        find_headless_browser, CdpSession, DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
    };
    use crate::preview::PreviewServer;
    use std::collections::BTreeSet;
    use std::time::Instant;

    #[test]
    fn preview_serves_every_built_in_once_with_the_real_fields_and_prompt() {
        let ctx = ServerContext::new(PreviewScenario::Default);
        let (_, list) = response(&ctx, "GET", "/api/local/templates", "", &[]);
        let items = list["templates"].as_array().unwrap();
        let ids: BTreeSet<_> = items.iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), items.len());
        for t in bundled_templates() {
            assert!(ids.contains(t.id.as_str()), "{}", t.id);
            let path = format!("/api/local/templates/{}", t.id);
            let (status, detail) = response(&ctx, "GET", &path, "", &[]);
            assert_eq!(status, "200 OK");
            assert_eq!(detail["prompt"], t.words);
            assert_eq!(detail["level"], t.level.as_str());
            assert_eq!(detail["action"], t.effective_action().as_str());
            assert_eq!(detail["inputs"].as_array().unwrap().len(), t.blanks.len());
            for (i, blank) in t.blanks.iter().enumerate() {
                assert_eq!(detail["inputs"][i]["name"], blank.name);
                assert_eq!(detail["inputs"][i]["required"], blank.default.is_none());
            }
        }
    }

    #[test]
    fn preview_only_renders_even_if_the_factory_is_missing() {
        let ctx = ServerContext::new(PreviewScenario::NothingSetUp);
        let path = "/api/local/templates/bug-to-regression/render";
        let (status, err) = response(&ctx, "POST", path, "", br#"{"values":{"report":"  "}}"#);
        assert_eq!(status, "400 Bad Request");
        assert_eq!(err["missing_inputs"], json!(["report", "expected"]));
        let answers = br#"{"values":{"report":"Saw {expected}","expected":"zero"}}"#;
        let (status, data) = response(&ctx, "POST", path, "", answers);
        assert_eq!(status, "200 OK");
        assert!(data["rendered"]
            .as_str()
            .unwrap()
            .contains("Saw {expected}"));
        assert_eq!(data["ready"], false);
        assert!(data["missing_needs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "factory"));
        let (status, _) = response(
            &ctx,
            "POST",
            "/api/local/templates/bug-to-regression/run",
            "",
            answers,
        );
        assert_eq!(status, "405 Method Not Allowed");
        assert!(ctx.state.lock().unwrap().factories.is_empty());
    }

    #[test]
    fn recipe_links_open_and_preview_without_starting_a_job() {
        let Some(browser) = find_headless_browser() else {
            eprintln!("Skipping recipe link checks because no test browser is installed");
            return;
        };
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
        let mut page = CdpSession::launch(browser, deadline).unwrap();
        for id in ["bug-to-regression", "meeting-actions", "release-evidence"] {
            let url = format!("http://{}/#/templates/{id}", server.addr());
            let fields = page.open_and_wait(
                &url, 390, 844, false,
                "document.getElementById('template-render-form') && Array.from(document.querySelectorAll('[data-template-input]'), e => e.dataset.templateInput)",
                id, DEFAULT_STATE_WAIT_TIMEOUT,
            ).unwrap();
            let t = eva_templates::get_template(None, id).unwrap().template;
            assert_eq!(
                fields,
                json!(t.blanks.iter().map(|b| &b.name).collect::<Vec<_>>())
            );
            page.eval_promise(
                r#"for (const el of document.querySelectorAll('[data-template-input]')) {
                    el.value = 'Sample ' + el.name + (el.name === 'candidate' ? '' : '\nSecond line');
                    el.dispatchEvent(new Event('input', { bubbles: true }));
                }
                document.getElementById('template-render-btn').click();"#,
                deadline,
                id,
            )
            .unwrap();
            let rendered = page
                .wait_for_expression(
                    "document.getElementById('template-rendered-text')?.textContent",
                    id,
                    390,
                    844,
                    false,
                    deadline,
                    DEFAULT_STATE_WAIT_TIMEOUT,
                )
                .unwrap();
            let answers = t
                .blanks
                .iter()
                .map(|b| {
                    let extra = if b.name == "candidate" {
                        ""
                    } else {
                        "\nSecond line"
                    };
                    (b.name.clone(), format!("Sample {}{extra}", b.name))
                })
                .collect();
            assert_eq!(
                rendered,
                eva_templates::fill_template(&t, &answers).unwrap().words
            );
            if t.kind == TemplateKind::Factory {
                page.eval_promise(
                    "document.getElementById('template-open-factories-btn').click()",
                    deadline,
                    id,
                )
                .unwrap();
                let draft = page.wait_for_expression(
                    r#"document.getElementById('new-run-task') && ({
                        hash: location.hash,
                        task: document.getElementById('new-run-task').value,
                        review: document.getElementById('new-run-mode-explain-loop').checked,
                        launches: performance.getEntriesByType('resource')
                            .filter(entry => new URL(entry.name).pathname === '/api/wb/launch').length
                    })"#,
                    "review in Runs", 390, 844, false, deadline, DEFAULT_STATE_WAIT_TIMEOUT,
                ).unwrap();
                assert_eq!(
                    draft,
                    json!({"hash": "#/runs", "task": rendered, "review": true, "launches": 0})
                );
                continue;
            }
            let edited = page
                .eval_promise(
                    r#"(() => {
                    const input = document.querySelector('[data-template-input]');
                    input.focus();
                    input.value += ' edited';
                    input.dispatchEvent(new Event('input', { bubbles: true }));
                    return !document.getElementById('template-rendered-box') &&
                        document.activeElement === input &&
                        document.documentElement.scrollWidth <= window.innerWidth;
                })()"#,
                    deadline,
                    id,
                )
                .unwrap();
            assert_eq!(
                edited, true,
                "{id} should invalidate old previews without losing focus or overflowing"
            );
        }

        // Exercise both callback paths in a detached gallery, without submitting any work.
        let actions = page
            .eval_promise(
                r#"(async () => {
                const { renderTemplates } = await import('/ui/view-templates.js');
                const root = document.createElement('div');
                const id = 'bug-to-regression';
                const calls = [];
                const props = {
                    selectedId: id, detail: { id, kind: 'factory' },
                    rendered: { id, rendered: 'reviewed prompt' },
                    onOpenInFactories: () => calls.push('factories')
                };
                const button = () => root.querySelector('#template-open-factories-btn');
                renderTemplates(root, props);
                button().click();
                props.onDraftRun = (text) => calls.push(text);
                renderTemplates(root, props);
                calls.push(button().textContent);
                button().click();
                props.detail.kind = 'chat';
                renderTemplates(root, props);
                calls.push(button() === null);
                return calls;
            })()"#,
                deadline,
                "template action callbacks",
            )
            .unwrap();
        assert_eq!(
            actions,
            json!(["factories", "Review in Runs", "reviewed prompt", true])
        );
    }
}
