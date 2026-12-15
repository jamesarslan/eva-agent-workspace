//! Fixed, read-only GitHub.com queries through the user's own GitHub CLI.
//! No token, command, repository, URL or file path is accepted from a tool call.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{vendor_cli, Error};

#[cfg(test)]
mod tests;

pub const SUMMARY: &str = "github_repository_summary";
pub const RELEASES: &str = "github_recent_releases";
pub const COMMITS: &str = "github_recent_commits";
const VERIFY: &str = "GitHub CLI could not confirm one active account matching this login. Check gh auth status --active --hostname github.com on the computer running Eva.";
const SCOPE: &str = "GitHub CLI could not verify the saved login and repository. Check the exact names and repository access in Plugins.";
const INVALID: &str = "Choose one of the three GitHub reads and leave its arguments empty.";
const MAX_BYTES: usize = 32 * 1024;

type Checked<T> = Result<T, &'static str>;

trait Gh: Send + Sync {
    fn json(&self, args: &[&str], deadline: Instant) -> Option<Value>;
}

struct SystemGh(PathBuf);

impl SystemGh {
    fn find() -> Result<Self, Error> {
        vendor_cli::launcher("gh").map(Self).ok_or_else(|| Error::validation("Install the official GitHub CLI on the computer running Eva. Check gh --version and restart Eva."))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = vendor_cli::command(&self.0, args);
        cmd.env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1");
        cmd
    }
}

impl Gh for SystemGh {
    fn json(&self, args: &[&str], deadline: Instant) -> Option<Value> {
        vendor_cli::read_json(self.command(args), deadline, MAX_BYTES)
    }
}

/// Only called when the owner explicitly requests a GitHub CLI sign-in check.
pub fn active_login() -> Result<String, Error> {
    active(&SystemGh::find()?, Instant::now() + Duration::from_secs(8)).map_err(Error::validation)
}

fn active(gh: &dyn Gh, deadline: Instant) -> Checked<String> {
    // --json can report failure with a successful exit. Request and check
    // only status metadata before contacting the selected repository.
    let status = gh
        .json(
            &[
                "auth",
                "status",
                "--hostname",
                "github.com",
                "--active",
                "--json",
                "hosts",
                "--jq",
                r#"[.hosts["github.com"][] | {login,active,state}]"#,
            ],
            deadline,
        )
        .ok_or(VERIFY)?;
    let [row] = status.as_array().ok_or(VERIFY)?.as_slice() else {
        return Err(VERIFY);
    };
    let login = row["login"]
        .as_str()
        .filter(|s| crate::store::valid_github_login(s))
        .ok_or(VERIFY)?;
    if row != &json!({"login":login,"active":true,"state":"success"}) {
        return Err(VERIFY);
    }
    Ok(login.to_string())
}

/// One immutable saved scope. Every read verifies the account both before
/// the repository request and in the very same response as the result.
pub struct Repository {
    gh: Box<dyn Gh>,
    login: String,
    repository: String,
}

impl Repository {
    pub fn open(login: String, repository: String) -> Result<Self, Error> {
        crate::store::validate_github_scope(&login, &repository)?;
        Ok(Self {
            gh: Box::new(SystemGh::find()?),
            login,
            repository,
        })
    }

    pub fn verify(&self) -> Checked<()> {
        self.query("").map(|_| ())
    }

    fn query(&self, fields: &str) -> Checked<Value> {
        let deadline = Instant::now() + Duration::from_secs(8);
        let (owner, name) = self.repository.split_once('/').ok_or(SCOPE)?;
        if active(self.gh.as_ref(), deadline)? != self.login {
            return Err(VERIFY);
        }
        let query = format!("query=query($owner:String!,$name:String!){{viewer{{login}} repository(owner:$owner,name:$name,followRenames:false){{nameWithOwner {fields}}}}}");
        let mut response = self
            .gh
            .json(
                &[
                    "api",
                    "--hostname",
                    "github.com",
                    "graphql",
                    "-f",
                    &query,
                    "-f",
                    &format!("owner={owner}"),
                    "-f",
                    &format!("name={name}"),
                ],
                deadline,
            )
            .ok_or(SCOPE)?;
        if response.get("errors").is_some()
            || response["data"]["viewer"]["login"] != self.login
            || response["data"]["repository"]["nameWithOwner"] != self.repository
        {
            return Err(SCOPE);
        }
        Ok(response["data"]["repository"].take())
    }

    pub fn read(&self, tool: &str, args: &Value) -> Checked<Value> {
        if !args.as_object().is_some_and(|o| o.is_empty()) {
            return Err(INVALID);
        }
        let mut result = json!({"repository":self.repository});
        match tool {
            SUMMARY => {
                let repo = self.query("isPrivate isArchived pushedAt defaultBranchRef{name}")?;
                result["private"] = json!(repo["isPrivate"].as_bool().ok_or(SCOPE)?);
                result["archived"] = json!(repo["isArchived"].as_bool().ok_or(SCOPE)?);
                result["default_branch"] =
                    json!(repo["defaultBranchRef"]["name"].as_str().map(label));
                result["pushed_at"] = timestamp(&repo["pushedAt"])?;
            }
            RELEASES => {
                let repo = self.query("releases(first:5,orderBy:{field:CREATED_AT,direction:DESC}){nodes{tagName name isDraft isPrerelease publishedAt}}")?;
                let mut entries = Vec::new();
                for node in repo["releases"]["nodes"]
                    .as_array()
                    .ok_or(SCOPE)?
                    .iter()
                    .take(5)
                {
                    if node["isDraft"] != false || node["publishedAt"].is_null() {
                        continue;
                    }
                    entries.push(json!({
                        "tag":label(node["tagName"].as_str().ok_or(SCOPE)?),
                        "name":node["name"].as_str().map(label),
                        "prerelease":node["isPrerelease"].as_bool().ok_or(SCOPE)?,
                        "published_at":timestamp(&node["publishedAt"])?,
                    }));
                }
                result["releases"] = Value::Array(entries);
            }
            COMMITS => {
                let repo = self.query("defaultBranchRef{name target{... on Commit{history(first:5){nodes{oid committedDate messageHeadline}}}}}")?;
                let branch = repo.get("defaultBranchRef").ok_or(SCOPE)?;
                result["branch"] = json!(branch["name"].as_str().map(label));
                let mut entries = Vec::new();
                if !branch.is_null() {
                    for node in branch["target"]["history"]["nodes"]
                        .as_array()
                        .ok_or(SCOPE)?
                        .iter()
                        .take(5)
                    {
                        let oid = node["oid"]
                            .as_str()
                            .filter(|id| {
                                matches!(id.len(), 40 | 64)
                                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                            .ok_or(SCOPE)?;
                        entries.push(json!({
                            "commit":&oid[..12],
                            "subject":label(node["messageHeadline"].as_str().ok_or(SCOPE)?),
                            "committed_at":timestamp(&node["committedDate"])?,
                        }));
                    }
                }
                result["commits"] = Value::Array(entries);
            }
            _ => return Err(INVALID),
        }
        Ok(result)
    }
}

fn timestamp(value: &Value) -> Checked<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let time =
        chrono::DateTime::parse_from_rfc3339(value.as_str().ok_or(SCOPE)?).map_err(|_| SCOPE)?;
    Ok(json!(time.to_utc().to_rfc3339()))
}

// Repository text is untrusted. Never pass through whole response objects,
// commit bodies, release notes, author metadata or terminal escape characters.
fn label(value: &str) -> String {
    let value: String = value
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let lower = value.to_ascii_lowercase();
    if [
        "github_pat_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "authorization:",
        "bearer ",
        "password=",
        "token=",
        "://",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return "[redacted]".to_string();
    }
    value.chars().take(160).collect()
}
