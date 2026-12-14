//! Interactive GitHub discovery. Only the connected account's live catalogue can supply a tool.
use super::{bound_utf8, McpToolDef, PluginCandidate};
use chrono::DateTime;
use serde_json::{json, Value};

pub(super) const GUIDE: &str = "
For GitHub-only questions use the selected GitHub plugin. Avoid local files, skills and commands. Call load_tools first, then use_plugin_tool with the exact returned name and schema. Verify the owner and requested visibility. Ask which account, repository or meaning of 'latest' if unclear. Distinguish metadata (updated_at), pushes (pushed_at), commits (branch and SHA) and published releases (published_at). Cite returned names, links, IDs and dates. Check pagination and missing fields before claiming a ranking. Report partial coverage and failures explicitly.";

pub(super) fn account(c: &PluginCandidate) -> bool {
    !c.account_id.starts_with("custom:")
        && (c.key == "github"
            || c.key
                .strip_prefix("github-")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Topic {
    Push,
    Update,
    Release,
    Commit,
    Activity,
    Other,
}

impl Topic {
    // Hints only. Never choose an account, call a tool or change its arguments on the user's behalf.
    pub(super) fn new(question: &str) -> Self {
        let q = question
            .split_whitespace()
            .filter(|w| !w.contains(['\\', '/']))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| q.contains(w));
        let push = has(&["push", "gönderim"]);
        let update = has(&[
            "updated_at",
            "last updated",
            "recently updated",
            "senast uppdaterade",
            "son güncellenen",
            "güncellenmiş",
        ]);
        let release = has(&[
            "release",
            "published_at",
            "sürüm",
            "yayımlan",
            "yayınlan",
            "senaste version",
        ]);
        let commit = has(&["commit", "işleme geçmişi"]);
        // Preserve the full response for content requests, including drafts.
        if release
            && has(&[
                "release notes",
                "changelog",
                "draft",
                "sürüm not",
                "taslak",
                "utkast",
                "versionsnyheter",
            ])
        {
            return Self::Other;
        }
        let recent = has(&[
            "activity",
            "senaste",
            "aktivitet",
            "latest",
            "recent",
            "updates",
            "güncelle",
            "hareket",
        ]);
        match (push, update, release, commit) {
            (true, false, false, false) => Self::Push,
            (false, true, false, false) => Self::Update,
            (false, false, true, false) => Self::Release,
            (false, false, false, true) => Self::Commit,
            (false, false, false, false) if !recent => Self::Other,
            _ => Self::Activity,
        }
    }

    fn priority(self, name: &str) -> usize {
        match (self, name) {
            (Self::Release, "get_latest_release") | (Self::Commit, "list_commits") => 0,
            (Self::Release, "list_releases") => 1,
            (_, "search_repositories") => 2,
            (_, "get_me") => 3,
            (_, "list_commits" | "list_releases" | "get_latest_release") => 4,
            _ => 5,
        }
    }

    // The harness clips teaching errors on small models. Put real names ahead of schemas.
    pub(super) fn correction(self, key: &str, defs: &[McpToolDef]) -> String {
        if defs.is_empty() {
            return format!(
                "GitHub account {key} advertised no tools. Explain that no result is available."
            );
        }
        let mut names: Vec<_> = defs.iter().map(|d| d.name.as_str()).collect();
        names.sort_by_key(|name| self.priority(name));
        names.truncate(5);
        format!(
            "Unknown GitHub tool. Call use_plugin_tool with plugin {key}. Available names include {}. Check load_tools for the matching arguments. Never guess a name.",
            names.join(", ")
        )
    }

    /// Keep a compact index and complete schemas. Never turn a cut-off schema into a valid call.
    pub(super) fn catalogue(
        self,
        key: &str,
        defs: &[McpToolDef],
        requested: Option<&str>,
        limit: usize,
    ) -> Value {
        if requested.is_some_and(|name| !defs.iter().any(|d| d.name == name)) {
            return json!({"plugin": key, "error": self.correction(key, defs)});
        }
        let mut ordered: Vec<_> = defs.iter().collect();
        ordered.sort_by_key(|d| (requested != Some(&d.name), self.priority(&d.name)));
        let mut out = json!({
            "plugin": key, "tool_count": defs.len(), "tools": [], "tools_without_schema": [],
            "usage": "Call use_plugin_tool with plugin, tool and arguments. To see another schema, call load_tools with names and an exact name in tool."
        });
        let mut left = limit.saturating_sub(out.to_string().len());
        // Reserve room for names so a high-volume catalogue remains navigable.
        let mut names = if requested.is_none() { left / 3 } else { 0 };
        for d in ordered {
            let item = json!({
                "name": d.name,
                "description": bound_utf8(d.description.as_deref().or(d.title.as_deref()).unwrap_or(""), 160),
                "parameters": d.input_schema
            });
            let cost = item.to_string().len() + 1;
            if cost <= left.saturating_sub(names) && requested.is_none_or(|n| n == d.name) {
                out["tools"].as_array_mut().unwrap().push(item);
                left -= cost;
            } else {
                let name = json!(d.name);
                let cost = name.to_string().len() + 1;
                if cost <= left {
                    out["tools_without_schema"]
                        .as_array_mut()
                        .unwrap()
                        .push(name);
                    left -= cost;
                    names = names.saturating_sub(cost);
                }
            }
        }
        out
    }

    /// Preserve whole evidence rows before the generic UTF-8 output cap is applied.
    pub(super) fn evidence(
        self,
        tool: &str,
        text: &str,
        page: u64,
        limit: usize,
    ) -> Option<String> {
        let field = match (self, tool) {
            (Self::Push, "search_repositories") => Some("pushed_at"),
            (Self::Update, "search_repositories") => Some("updated_at"),
            (Self::Activity, "search_repositories") => None,
            (Self::Release, "list_releases") => Some("published_at"),
            _ => return None,
        };
        let raw = serde_json::from_str::<Value>(text).unwrap_or_default();
        let Some(items) = raw["items"].as_array().or_else(|| raw.as_array()) else {
            return Some(format!("Unverified response. No reliable ranking.\n{text}"));
        };
        let total = raw["total_count"].as_u64();
        let incomplete = raw["incomplete_results"] == true;
        let mut rows: Vec<_> = items
            .iter()
            .filter(|row| field != Some("published_at") || row["draft"] != true)
            .map(|row| {
                let date = field
                    .and_then(|key| row[key].as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
                (date, row)
            })
            .collect();
        let missing = if field.is_some() {
            rows.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
            rows.iter().filter(|(date, _)| date.is_none()).count()
        } else {
            0
        };
        let mut out = json!({
            "ranked_by": field, "scope":"returned page only", "page": page,
            "received": items.len(), "total_count": total, "items": [],
            "missing_or_invalid_dates": missing,
            "partial": incomplete || page != 1 || total != Some(items.len() as u64) || missing > 0
        });
        if missing > 0 && missing == rows.len() {
            out["ranked_by"] = Value::Null;
            out["warning"] = json!(
                "No usable timestamps. Check the advertised fields before ranking these results."
            );
        }
        if field.is_none() {
            out["clarify"] = json!(
                "Ask whether latest means a push, metadata update, commit or published release."
            );
        }
        let mut left = limit.saturating_sub(out.to_string().len());
        for (_, row) in rows {
            let mut item = json!({});
            for key in [
                "full_name",
                "name",
                "html_url",
                "pushed_at",
                "updated_at",
                "tag_name",
                "published_at",
                "prerelease",
                "private",
                "visibility",
                "default_branch",
            ] {
                if row[key].is_string() || row[key].is_boolean() {
                    item[key] = row[key].clone();
                }
            }
            let cost = item.to_string().len() + 1;
            if cost > left {
                out["partial"] = json!(true);
                break;
            }
            out["items"].as_array_mut().unwrap().push(item);
            left -= cost;
        }
        Some(out.to_string())
    }
}

pub(super) fn failed(error: &str) -> String {
    format!("GitHub returned no verified result for this call. Report the failure or partial coverage. Do not infer activity from local files.\n{error}")
}
