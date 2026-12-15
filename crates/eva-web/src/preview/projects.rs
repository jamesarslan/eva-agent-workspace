//! Preview answers for projects (`/api/local/projects*`) and the server folder picker
//! (`/api/local/folders`). Shared by Chat, Work, and Build, so it lives in one place.

use std::io;
use std::net::TcpStream;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{write_json, PreviewScenario};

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
pub(crate) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<ProjectsPreview>,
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
                    "parent": Value::Null,
                    "folders": [
                        { "name": "sample-workspace", "path": "/home/remote/sample-workspace", "is_repo": true, "is_project": false },
                        { "name": "factories", "path": "/home/remote/factories", "is_repo": false, "is_project": false }
                    ],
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
            let list: Vec<Value> = st.projects.iter().map(PreviewProject::to_json).collect();
            let suggestions: Vec<Value> = if st.projects.iter().any(|p| p.folder == "/home/user/dev/api-service") {
                Vec::new()
            } else {
                vec![json!({ "folder": "/home/user/dev/api-service", "name": "api-service" })]
            };
            write_json(stream, "200 OK", &json!({ "projects": list, "suggestions": suggestions }), head_only)?;
            return Ok(true);
        }
        if method == "POST" {
            let input = body_json(body);
            let folder = input["folder"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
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
                let existing = existing.to_json();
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
            let name = input["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| folder.rsplit('/').next().unwrap_or("project").to_string());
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
            let input = body_json(body);
            let mut changed = false;
            if let Some(name) = input["name"].as_str() {
                let name = name.trim();
                if name.is_empty() {
                    write_json(
                        stream,
                        "400 Bad Request",
                        &json!({ "error": "A project needs a name.", "code": "bad_request", "field": "name" }),
                        false,
                    )?;
                    return Ok(true);
                }
                st.projects[idx].name = name.to_string();
                changed = true;
            }
            if let Some(shown) = input["shown"].as_bool() {
                st.projects[idx].shown = shown;
                changed = true;
            }
            if let Some(sandbox) = input["sandbox_enabled"].as_bool() {
                st.projects[idx].sandbox_enabled = sandbox;
                changed = true;
            }
            if !changed {
                write_json(
                    stream,
                    "400 Bad Request",
                    &json!({ "error": "Nothing to change.", "code": "bad_request" }),
                    false,
                )?;
                return Ok(true);
            }
            write_json(stream, "200 OK", &json!({ "project": st.projects[idx].to_json() }), false)?;
            return Ok(true);
        }
        if method == "DELETE" {
            st.projects.remove(idx);
            write_json(stream, "200 OK", &json!({ "removed": true, "chats_kept": 0 }), false)?;
            return Ok(true);
        }
        if is_get {
            write_json(stream, "200 OK", &json!({ "project": st.projects[idx].to_json() }), head_only)?;
            return Ok(true);
        }
    }

    Ok(false)
}
