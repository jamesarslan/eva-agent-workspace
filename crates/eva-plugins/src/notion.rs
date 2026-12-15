//! Fixed Notion CLI reads for one saved workspace, connection and page.
//! The vendor CLI owns authorization. Tool calls take no arguments.

use crate::{vendor_cli, Error};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

pub const SUMMARY: &str = "notion_page_summary";
pub const EXCERPT: &str = "notion_page_excerpt";
const VERIFY: &str =
    "Check your Notion CLI sign-in, workspace and system keychain on the computer running Eva.";
const SCOPE: &str = "Could not verify the saved Notion page. Check its ID and your access to it in the selected workspace.";
const INVALID: &str = "Choose a saved Notion page tool and leave its arguments empty.";
const MAX_BLOCKS: usize = 10;

type Checked<T> = Result<T, &'static str>;

/// Accept only compact or hyphenated UUIDs, never links, names or API paths.
pub(crate) fn canonical_id(value: &str) -> Option<String> {
    if !matches!(value.len(), 32 | 36)
        || !value.bytes().enumerate().all(|(i, b)| {
            if value.len() == 36 && matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    let id = value.replace('-', "").to_ascii_lowercase();
    if id.bytes().all(|b| b == b'0') {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}

fn id(value: &Value) -> Option<String> {
    canonical_id(value.as_str()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read<'a> {
    Identity,
    Page(&'a str),
    Children(&'a str),
}

trait Ntn: Send + Sync {
    fn get(&self, workspace: Option<&str>, read: Read<'_>, deadline: Instant) -> Option<Value>;
}

struct SystemNtn(PathBuf);

impl SystemNtn {
    fn find() -> Result<Self, Error> {
        vendor_cli::launcher("ntn").map(Self).ok_or_else(|| {
            Error::validation(
                "Install the official Notion CLI on the computer running Eva and restart Eva.",
            )
        })
    }
}

impl Ntn for SystemNtn {
    fn get(&self, workspace: Option<&str>, read: Read<'_>, deadline: Instant) -> Option<Value> {
        let path = match read {
            Read::Identity => "v1/users/me".to_string(),
            Read::Page(id) => format!("v1/pages/{id}"),
            Read::Children(id) => format!("v1/blocks/{id}/children"),
        };
        let mut cmd = vendor_cli::command(
            &self.0,
            &["api", &path, "-X", "GET", "--notion-version", "2026-03-11"],
        );
        // Never consult a project's workers.json or a caller's token or profile overrides.
        cmd.current_dir(self.0.ancestors().last()?)
            .env("NOTION_KEYRING", "1");
        if let Some(value) = workspace {
            cmd.env("NOTION_WORKSPACE_ID", value);
        }
        if matches!(read, Read::Children(_)) {
            cmd.arg(format!("page_size=={MAX_BLOCKS}"));
        }
        vendor_cli::read_json(cmd, deadline, 128 * 1024)
    }
}

/// Metadata for the owner-only connection check, never a username or credential.
#[derive(Debug, PartialEq, Eq)]
pub struct Connection {
    pub workspace_id: String,
    pub connection_id: String,
    pub workspace_name: Option<String>,
}

pub fn active_connection(workspace: Option<&str>) -> Result<Connection, Error> {
    let workspace = workspace
        .map(|s| {
            canonical_id(s).ok_or_else(|| {
                Error::validation(
                    "Enter the workspace ID or leave it blank to check the default workspace.",
                )
            })
        })
        .transpose()?;
    connection(&SystemNtn::find()?, workspace.as_deref(), deadline()).map_err(Error::validation)
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(8)
}

fn connection(ntn: &dyn Ntn, workspace: Option<&str>, deadline: Instant) -> Checked<Connection> {
    let data = ntn.get(workspace, Read::Identity, deadline).ok_or(VERIFY)?;
    if data["object"] != "user" || !matches!(data["type"].as_str(), Some("bot" | "person")) {
        return Err(VERIFY);
    }
    let connection_id = id(&data["id"]).ok_or(VERIFY)?;
    let source = if data["type"] == "bot" {
        &data["bot"]
    } else {
        &data
    };
    let workspace_id = id(&source["workspace_id"]).ok_or(VERIFY)?;
    if workspace.is_some_and(|target| target != workspace_id) {
        return Err(VERIFY);
    }
    let workspace_name = source["workspace_name"].as_str().and_then(|s| text(s, 80));
    Ok(Connection {
        workspace_id,
        connection_id,
        workspace_name,
    })
}

pub struct Page {
    ntn: Box<dyn Ntn>,
    workspace: String,
    connection: String,
    page: String,
}

impl Page {
    pub fn open(workspace: &str, connection: &str, page: &str) -> Result<Self, Error> {
        let checked = |s| {
            canonical_id(s).ok_or_else(|| {
                Error::validation(
                    "Confirm the Notion workspace, connection and page IDs in Plugins.",
                )
            })
        };
        Ok(Self {
            workspace: checked(workspace)?,
            connection: checked(connection)?,
            page: checked(page)?,
            ntn: Box::new(SystemNtn::find()?),
        })
    }

    fn verify_connection(&self, deadline: Instant) -> Checked<()> {
        if connection(self.ntn.as_ref(), Some(&self.workspace), deadline)?.connection_id
            != self.connection
        {
            return Err(VERIFY);
        }
        Ok(())
    }

    pub fn verify(&self) -> Checked<()> {
        self.read(SUMMARY, &json!({})).map(|_| ())
    }

    pub fn read(&self, tool: &str, args: &Value) -> Checked<Value> {
        if !matches!(tool, SUMMARY | EXCERPT) || !args.as_object().is_some_and(|a| a.is_empty()) {
            return Err(INVALID);
        }
        let deadline = deadline();
        self.verify_connection(deadline)?;
        let get = |read| {
            self.ntn
                .get(Some(&self.workspace), read, deadline)
                .ok_or(SCOPE)
        };
        let page = get(Read::Page(&self.page))?;
        if page["object"] != "page"
            || id(&page["id"]).as_ref() != Some(&self.page)
            || page["archived"] == true
            || page["in_trash"] == true
        {
            return Err(SCOPE);
        }
        let result = if tool == SUMMARY {
            let title = page["properties"]
                .as_object()
                .and_then(|obj| obj.values().find(|p| p["type"] == "title"))
                .and_then(|p| rich_text(&p["title"]));
            let edited = chrono::DateTime::parse_from_rfc3339(
                page["last_edited_time"].as_str().ok_or(SCOPE)?,
            )
            .map_err(|_| SCOPE)?;
            json!({"title":title,"last_edited_time":edited.to_utc().to_rfc3339()})
        } else {
            self.excerpt(&get(Read::Children(&self.page))?)?
        };
        // The vendor CLI resolves its sign-in independently for each process.
        // Discard the response if that connection changed during the read.
        self.verify_connection(deadline)?;
        Ok(result)
    }

    fn excerpt(&self, list: &Value) -> Checked<Value> {
        let rows = list["results"].as_array().ok_or(SCOPE)?;
        if list["object"] != "list" || rows.len() > MAX_BLOCKS {
            return Err(SCOPE);
        }
        let mut lines = Vec::new();
        for row in rows {
            let parent = &row["parent"];
            let parent_id = match parent["type"].as_str() {
                Some("page_id") => id(&parent["page_id"]),
                Some("block_id") => id(&parent["block_id"]),
                _ => None,
            };
            if row["object"] != "block" || parent_id.as_ref() != Some(&self.page) {
                return Err(SCOPE);
            }
            if row["archived"] == true || row["in_trash"] == true {
                continue;
            }
            if let Some(
                kind @ ("paragraph" | "heading_1" | "heading_2" | "heading_3"
                | "numbered_list_item" | "bulleted_list_item" | "to_do" | "quote"),
            ) = row["type"].as_str()
            {
                if let Some(line) = rich_text(&row[kind]["rich_text"]) {
                    lines.push(line);
                }
            }
        }
        Ok(json!({"excerpt":lines,"has_more":list["has_more"].as_bool().ok_or(SCOPE)?}))
    }
}

fn rich_text(parts: &Value) -> Option<String> {
    let mut line = String::new();
    for span in parts.as_array()? {
        if span["type"] == "text" && span["href"].is_null() && span["text"]["link"].is_null() {
            line.push_str(span["plain_text"].as_str()?);
        }
    }
    text(&line, 240)
}

fn text(value: &str, max: usize) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c,
                    '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if value.is_empty()
        || [
            "://",
            "www.",
            "x-amz-",
            "signature=",
            "token=",
            "authorization:",
            "password=",
            "bearer ",
            "ntn_",
            "secret_",
            "github_pat_",
            "ghp_",
            "xoxb-",
            "xoxp-",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return None;
    }
    Some(value.chars().take(max).collect())
}
