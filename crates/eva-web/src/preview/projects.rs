//! Preview answers for projects (`/api/local/projects*`) and the server folder picker
//! (`/api/local/folders`). Shared by Chat, Work, and Build, so it lives in one place.

use std::io;
use std::net::TcpStream;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{threads, write_json, PreviewScenario, PreviewState};

/// One preview project, shaped like the daemon's `Project`.
#[derive(Clone, Debug)]
pub(crate) struct PreviewProject {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub shown: bool,
    pub sandbox_enabled: bool,
}

impl PreviewProject {
    fn update(&mut self, body: &[u8]) -> Result<(), threads::Reply> {
        let input = body_json(body);
        if !input.is_object() {
            return Err(threads::bad("Send a JSON object."));
        }
        let name = match &input["name"] {
            Value::Null => None,
            Value::String(raw) => Some(threads::clean_name(raw).ok_or_else(|| {
                ("400 Bad Request", json!({"code":"empty_name","error":"A project needs a name."}))
            })?),
            _ => return Err(threads::bad("The name must be text.")),
        };
        let flag = |key: &str| match &input[key] {
            Value::Null => Ok(None),
            Value::Bool(value) => Ok(Some(*value)),
            _ => Err(threads::bad(&format!("{key} must be true or false."))),
        };
        let shown = flag("shown")?;
        let sandbox = flag("sandbox_enabled")?;
        if name.is_none() && shown.is_none() && sandbox.is_none() {
            return Err(threads::bad("Send a new name, shown true or false, or sandbox_enabled true or false."));
        }
        if let Some(name) = name {
            self.name = name;
        }
        self.shown = shown.unwrap_or(self.shown);
        self.sandbox_enabled = sandbox.unwrap_or(self.sandbox_enabled);
        Ok(())
    }

    fn summary(&self, chats: &PreviewState) -> Value {
        let rows = chats.threads.iter().filter(|t| t["project_id"] == self.id);
        let mut out = self.to_json();
        out["chats"] = json!(rows.clone().count());
        out["last_chat_at"] = json!(rows.filter_map(|t| t["updated_at"].as_str()).max());
        out
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "folder": self.folder,
            "shown": self.shown,
            "sandbox_enabled": self.sandbox_enabled,
            "folder_exists": true,
            "chats": 0,
            "last_chat_at": null,
            "created_at": "2026-12-01T09:00:00Z",
        })
    }
}

/// Mutable project list for one preview server.
pub(crate) struct ProjectsPreview {
    pub projects: Vec<PreviewProject>,
    next_id: u32,
}

impl ProjectsPreview {
    pub fn new(scenario: PreviewScenario) -> Self {
        let projects = if scenario == PreviewScenario::NothingSetUp {
            Vec::new()
        } else {
            vec![
                PreviewProject {
                    id: "p_demo".to_string(),
                    name: "demo-repo".to_string(),
                    folder: "/home/user/demo-repo".to_string(),
                    shown: true,
                    sandbox_enabled: true,
                },
                PreviewProject {
                    id: "p_web".to_string(),
                    name: "web-app".to_string(),
                    folder: "/home/user/dev/web-app".to_string(),
                    shown: true,
                    sandbox_enabled: false,
                },
                // The Work space's demo sessions run in these two.
                PreviewProject {
                    id: "p_notes".to_string(),
                    name: "notes-app".to_string(),
                    folder: "/home/user/notes-app".to_string(),
                    shown: true,
                    sandbox_enabled: false,
                },
                PreviewProject {
                    id: "p_api".to_string(),
                    name: "example-api".to_string(),
                    folder: "/home/user/example-api".to_string(),
                    shown: true,
                    sandbox_enabled: true,
                },
            ]
        };
        Self { projects, next_id: 1 }
    }

    #[allow(dead_code)]
    pub fn find(&self, id: &str) -> Option<&PreviewProject> {
        self.projects.iter().find(|p| p.id == id)
    }
}

/// The neutral folder tree the preview folder picker walks.
fn folder_children(path: &str) -> Option<Vec<(&'static str, &'static str, bool)>> {
    // (name, full path, is_repo)
    let list: Vec<(&'static str, &'static str, bool)> = match path {
        "/home/user" => vec![
            ("demo-repo", "/home/user/demo-repo", true),
            ("dev", "/home/user/dev", false),
            ("notes", "/home/user/notes", false),
        ],
        "/home/user/dev" => vec![
            ("api-service", "/home/user/dev/api-service", true),
            ("web-app", "/home/user/dev/web-app", true),
        ],
        "/home/user/demo-repo" => vec![("docs", "/home/user/demo-repo/docs", false), ("src", "/home/user/demo-repo/src", false)],
        "/home/user/notes"
        | "/home/user/dev/api-service"
        | "/home/user/dev/web-app"
        | "/home/user/demo-repo/docs"
        | "/home/user/demo-repo/src" => vec![],
        _ => return None,
    };
    Some(list)
}

fn parent_of(path: &str) -> Option<String> {
    if path == "/home/user" {
        return None;
    }
    path.rsplit_once('/').map(|(p, _)| p.to_string())
}

fn body_json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// Answers project and folder routes. Returns `Ok(true)` when the request was handled.
pub(super) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<ProjectsPreview>,
    chats: &Mutex<PreviewState>,
) -> io::Result<bool> {
    let is_get = method == "GET" || method == "HEAD";
    let head_only = method == "HEAD";

    if path == "/api/local/folders" && is_get {
        let machine = super::query_param(query, "machine")
            .unwrap_or_default()
            .trim()
            .to_string();
        let raw = super::query_param(query, "path").unwrap_or_default();
        if !machine.is_empty() && !machine.eq_ignore_ascii_case("local") {
            let known_machine = matches!(machine.as_str(), "gpu-box" | "build-box" | "build-node" | "remote");
            if !known_machine {
                write_json(
                    stream,
                    "400 Bad Request",
                    &json!({ "error": format!("Unknown machine '{machine}'."), "code": "unknown_machine" }),
                    head_only,
                )?;
                return Ok(true);
            }
            let want = raw.trim().trim_end_matches('/');
            let cur = if want.is_empty() || want == "~" { "/home/remote" } else { want };
            write_json(
                stream,
                "200 OK",
                &json!({
                    "path": cur,
                    "parent": (cur != "/home/remote").then_some("/home/remote"),
                    "folders": if cur == "/home/remote" { json!([
                        { "name": "sample-workspace", "path": "/home/remote/sample-workspace", "is_repo": true, "is_project": machine == "gpu-box" },
                        { "name": "factories", "path": "/home/remote/factories", "is_repo": false, "is_project": false }
                    ]) } else { json!([]) },
                    "truncated": false,
                    "machine": machine
                }),
                head_only,
            )?;
            return Ok(true);
        }
        let want = raw.trim().trim_end_matches('/');
        let want = if want.is_empty() || want == "~" { "/home/user" } else { want };
        let Some(children) = folder_children(want) else {
            write_json(
                stream,
                "400 Bad Request",
                &json!({ "error": "That folder is not inside your home folder.", "code": "outside_home" }),
                head_only,
            )?;
            return Ok(true);
        };
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        let folders: Vec<Value> = children
            .iter()
            .map(|(name, full, is_repo)| {
                json!({
                    "name": name,
                    "path": full,
                    "is_repo": is_repo,
                    "is_project": st.projects.iter().any(|p| p.folder == *full),
                })
            })
            .collect();
        write_json(
            stream,
            "200 OK",
            &json!({ "path": want, "parent": parent_of(want), "folders": folders, "truncated": false }),
            head_only,
        )?;
        return Ok(true);
    }

    if path == "/api/local/projects" {
        if is_get {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            let mut list: Vec<Value> = {
                let app = chats.lock().unwrap_or_else(|e| e.into_inner());
                st.projects.iter().map(|p| p.summary(&app)).collect()
            };
            let suggestions: Vec<Value> = if st.projects.iter().any(|p| p.folder == "/home/user/dev/api-service") {
                Vec::new()
            } else {
                vec![json!({ "folder": "/home/user/dev/api-service", "name": "api-service" })]
            };
            drop(st);
            // Same order as the daemon, including the project a chat just moved into.
            list.sort_by_key(|p| (
                p["shown"] != true,
                std::cmp::Reverse(p["last_chat_at"].as_str().map(str::to_owned)),
                p["name"].as_str().unwrap_or("").to_lowercase(),
                p["id"].as_str().unwrap_or("").to_owned(),
            ));
            write_json(stream, "200 OK", &json!({ "projects": list, "suggestions": suggestions }), head_only)?;
            return Ok(true);
        }
        if method == "POST" {
            let input = body_json(body);
            let folder = input["folder"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
            // A remote selection can have the same path as a local sample folder.
            let invalid = if !input.is_object() {
                Some(threads::bad("Send a JSON object."))
            } else if (!input["machine"].is_null() && input["machine"] != "local")
                || folder.split_once(':').is_some_and(|(host, path)| !host.is_empty() && !host.contains('/') && path.starts_with('/'))
            {
                Some(("400 Bad Request", json!({"code":"paired_folder","error":"Open Eva on the paired computer to add its project."})))
            } else if !input["sandbox_enabled"].is_null() && !input["sandbox_enabled"].is_boolean() {
                Some(threads::bad("sandbox_enabled must be true or false."))
            } else if input.get("create_child").is_some_and(|name| !name.is_string()) {
                Some(threads::bad("Enter a new folder name."))
            } else {
                None
            };
            if let Some((status, error)) = invalid {
                write_json(stream, status, &error, false)?;
                return Ok(true);
            }
            if folder.is_empty() {
                write_json(
                    stream,
                    "400 Bad Request",
                    &json!({ "error": "Choose a folder first.", "code": "empty", "field": "folder" }),
                    false,
                )?;
                return Ok(true);
            }
            if folder_children(&folder).is_none() {
                write_json(
                    stream,
                    "400 Bad Request",
                    &json!({ "error": "That folder does not exist on the server.", "code": "missing", "field": "folder" }),
                    false,
                )?;
                return Ok(true);
            }
            let folder = if let Some(child) = input["create_child"].as_str() {
                let child = child.trim();
                if child.is_empty() || child.starts_with('.') || child.contains(['/', '\\', ':']) {
                    write_json(stream, "400 Bad Request",
                        &json!({"error":"Choose a single folder name.", "code":"invalid", "field":"create_child"}), false)?;
                    return Ok(true);
                }
                let dest = format!("{folder}/{child}");
                if folder_children(&dest).is_some() {
                    write_json(stream, "409 Conflict",
                        &json!({"error":"A folder already exists there.", "code":"exists", "field":"create_child"}), false)?;
                    return Ok(true);
                }
                dest
            } else { folder };
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = st.projects.iter().find(|p| p.folder == folder) {
                let existing = existing.summary(&chats.lock().unwrap_or_else(|e| e.into_inner()));
                let name = existing["name"].as_str().unwrap_or("").to_string();
                write_json(
                    stream,
                    "409 Conflict",
                    &json!({
                        "error": format!("This folder is already the project \"{name}\"."),
                        "code": "already_added",
                        "project": existing,
                    }),
                    false,
                )?;
                return Ok(true);
            }
            let name = input["name"].as_str().and_then(threads::clean_name)
                .or_else(|| folder.rsplit('/').next().and_then(threads::clean_name))
                .unwrap_or_else(|| "project".into());
            let id = format!("p_new{}", st.next_id);
            st.next_id += 1;
            let project = PreviewProject {
                id,
                name,
                folder,
                shown: true,
                sandbox_enabled: input["sandbox_enabled"].as_bool().unwrap_or(false),
            };
            let out = project.to_json();
            st.projects.push(project);
            write_json(stream, "201 Created", &json!({ "project": out }), false)?;
            return Ok(true);
        }
    }

    if let Some(id) = path.strip_prefix("/api/local/projects/") {
        if id.is_empty() || id.contains('/') {
            return Ok(false);
        }
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(idx) = st.projects.iter().position(|p| p.id == id) else {
            write_json(
                stream,
                "404 Not Found",
                &json!({ "error": "There is no such project. It may have been removed.", "code": "no_such_project" }),
                head_only,
            )?;
            return Ok(true);
        };
        if method == "PATCH" {
            if let Err((status, error)) = st.projects[idx].update(body) {
                drop(st);
                write_json(stream, status, &error, false)?;
                return Ok(true);
            }
            let project = st.projects[idx].summary(&chats.lock().unwrap_or_else(|e| e.into_inner()));
            drop(st);
            write_json(stream, "200 OK", &json!({ "project": project }), false)?;
            return Ok(true);
        }
        if method == "DELETE" {
            let (status, reply) = {
                let mut app = chats.lock().unwrap_or_else(|e| e.into_inner());
                match threads::detach_project(&mut app, id) {
                    Ok(count) => {
                        st.projects.remove(idx);
                        ("200 OK", json!({ "removed": true, "chats_kept": count }))
                    }
                    Err(error) => error,
                }
            };
            drop(st);
            write_json(stream, status, &reply, false)?;
            return Ok(true);
        }
        if is_get {
            let project = st.projects[idx].summary(&chats.lock().unwrap_or_else(|e| e.into_inner()));
            drop(st);
            write_json(stream, "200 OK", &json!({ "project": project }), head_only)?;
            return Ok(true);
        }
    }

    Ok(false)
}
