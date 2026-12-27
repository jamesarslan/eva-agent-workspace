//! What the example apps may do, in the same words and shapes as Eva itself.

use serde_json::{json, Value};

const GROUPS: [(&str, &str, &str); 3] =
    [("reads", "Reads", "allow"), ("changes", "Changes", "ask"), ("danger", "Deletes, sends or pays", "ask")];
const PROGRAMS: [(&str, &str); 4] = [("claude", "Claude Chat"), ("codex", "Codex Chat"), ("omp", "OMP Chat"), ("pi", "Pi Chat")];

type Tool = (&'static str, &'static str, &'static str, &'static str, &'static str);

fn tools(service: &str) -> &'static [Tool] {
    match service {
        "github" => &[
            ("list_issues", "List issues", "Read open issues in a repository.", "reads", ""),
            ("read_pr", "Read pull request", "Read a pull request with its comments.", "reads", ""),
            ("create_issue", "Create issue", "Open a new issue in a repository.", "changes", ""),
            ("add_comment", "Add comment", "Write a comment on an issue.", "changes", "Others can see what it writes."),
            ("delete_branch", "Delete branch", "Delete a branch of a repository.", "danger", ""),
        ],
        "slack" => &[
            ("list_channels", "List channels", "Read the names of the channels.", "reads", ""),
            ("post_message", "Post message", "Send a message to a channel.", "danger", ""),
        ],
        _ => &[],
    }
}

fn rule<'a>(account: &'a Value, group: &str) -> &'a str {
    let first = GROUPS.iter().find(|(id, ..)| *id == group).map_or("ask", |row| row.2);
    account["access"]["groups"][group].as_str().unwrap_or(first)
}

/// `GET /api/local/plugins/{account}/tools`.
pub(super) fn report(account: &Value) -> Value {
    let all = tools(account["service"].as_str().unwrap_or(""));
    let groups: Vec<Value> = GROUPS
        .iter()
        .map(|&(id, label, _)| {
            let follows = rule(account, id);
            let rows: Vec<Value> = all
                .iter()
                .filter(|tool| tool.3 == id)
                .map(|&(name, title, summary, _, note)| {
                    let own = account["access"]["tools"][name].as_str();
                    json!({"name": name, "title": title, "summary": summary, "rule": own.unwrap_or(follows), "own": own,
                        "follows": follows, "note": note, "fresh": "", "print": name})
                })
                .collect();
            let different = rows.iter().filter(|row| row["rule"] != follows).count();
            json!({"id": id, "label": label, "rule": follows, "different": different, "fresh": 0, "tools": rows})
        })
        .collect();
    let programs: Vec<Value> = PROGRAMS
        .iter()
        .map(|&(id, label)| json!({"id": id, "label": label, "on": account["programs"][id] == true}))
        .collect();
    json!({"account_id": account["id"], "label": account["label"], "service": account["service"], "service_label": account["label"],
        "on": account["paused"] != true, "listed": if all.is_empty() { "" } else { "2026-12-20T09:00:00Z" },
        "looks_only": false, "fixed": "", "groups": groups, "programs": programs})
}

/// The tools that run without a question, as the list of plugins names them.
pub(super) fn alone(account: &Value) -> Vec<String> {
    let report = report(account);
    let groups = report["groups"].as_array().into_iter().flatten();
    groups
        .flat_map(|group| group["tools"].as_array().into_iter().flatten())
        .filter(|tool| tool["rule"] == "allow")
        .filter_map(|tool| tool["name"].as_str().map(String::from))
        .collect()
}

/// The buttons of an app's page. `None` for an address that Eva does not have.
pub(super) fn act(account: &mut Value, part: &str, input: &Value) -> Option<(&'static str, Value)> {
    let bad = |text: &str| Some(("400 Bad Request", json!({"error": text})));
    match part {
        "access" => {
            for part in ["groups", "tools"] {
                for (name, rule) in input[part].as_object().into_iter().flatten() {
                    let known = if part == "groups" {
                        GROUPS.iter().any(|(id, ..)| id == name)
                    } else {
                        tools(account["service"].as_str().unwrap_or("")).iter().any(|tool| tool.0 == name)
                    };
                    if !known || !(rule.is_null() || matches!(rule.as_str(), Some("allow" | "ask" | "off"))) {
                        return bad("Choose Allow, Ask or Off for an example tool.");
                    }
                    account["access"][part][name] = rule.clone();
                }
            }
            Some(("200 OK", report(account)))
        }
        "program" => {
            let Some((id, _)) = PROGRAMS.iter().find(|(id, _)| input["program"] == *id) else {
                return bad("Choose a program.");
            };
            account["programs"][*id] = json!(input["on"] == true);
            Some(("200 OK", report(account)))
        }
        "switch" => {
            account["paused"] = json!(input["on"] != true);
            Some(("200 OK", json!({"ok": true})))
        }
        "who" => {
            let who = &input["who"];
            account["only_for"] = if who == "everyone" { Value::Null } else { who.clone() };
            if account["enabled_harnesses"].as_array().is_none_or(Vec::is_empty) {
                account["enabled_harnesses"] = json!(["eva"]);
            }
            Some(("200 OK", json!({"ok": true})))
        }
        "check" if account["ready"] == true => Some(("200 OK", json!({"ok": true, "app": report(account)}))),
        "check" => Some((
            "200 OK",
            json!({"ok": false, "problem": "This example is offline.", "sign_in_again": false, "refused_key": false}),
        )),
        _ => None,
    }
}
