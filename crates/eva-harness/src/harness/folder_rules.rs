//! The rules of a folder: its own `AGENTS.md` or `CLAUDE.md`, for the model when a call first
//! touches that folder. The rules of the whole workspace come with the facts about the place.
//!
//! The text is kept beside the messages and stands under the result of that call in every request,
//! so shortening the result does not lose it. Only a summary that takes the place of the call
//! does, and the next touch brings it back. It is guidance and no more: approvals are decided
//! elsewhere, and never by a text.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::repeats::Visible;
use super::Harness;
use crate::message::Message;
use crate::session::{FolderRules, Session};
use crate::tools::walk::holds_no_project_files;
use crate::work_context::{rules_file, CHARS_PER_TOKEN, RULE_FILES};
use crate::workspace::Workspace;

const FILE_TOOLS: &[&str] = &["read_file", "write_file", "edit_file", "list_dir", "search_files"];

/// The rules of one folder take a 20th of the window and all together a 10th, but no more than this.
const MOST_TOKENS: usize = 2_000;
const MOST_TOGETHER: usize = 6_000;
/// With less room the model only hears where the rules are.
const FEWEST_TOKENS: usize = 100;
/// About what the words around the rules take.
const FRAME_TOKENS: usize = 100;
/// A command can carry a whole script.
const MOST_WORDS: usize = 200;

/// What a call did, as far as it matters here.
pub(super) struct Touch<'a> {
    pub(super) tool: &'a str,
    pub(super) args: &'a Value,
    pub(super) failed: bool,
}

impl Harness {
    /// The rules of the folders this call touched that the model does not have, the outermost
    /// folder first. They belong to the next message of the session.
    pub(super) fn new_folder_rules(
        &self,
        session: &Session,
        touch: &Touch<'_>,
        visible: &Visible<'_>,
    ) -> Vec<FolderRules> {
        let mut new: Vec<FolderRules> = Vec::new();
        if !self.config.tuning.folder_rules {
            return new;
        }
        let has = |rules: &FolderRules, file: &str| {
            rules.file == file && (!rules.text.is_empty() || visible.is_whole(rules.message))
        };
        for folder in touched_folders(&self.workspace, touch) {
            for (path, file) in RULE_FILES.iter().filter_map(|name| find(&self.workspace, &folder, name)) {
                if in_force(session).chain(&new).any(|rules| has(rules, &file)) {
                    break;
                }
                let in_use = in_force(session).chain(&new).map(|rules| tokens(&rules.text)).sum();
                let Some(text) = self.rules_text_of(session, &folder, &file, in_use) else { continue };
                let text = if touch.shows(&self.workspace, &path) { String::new() } else { text };
                new.push(FolderRules { message: session.messages().len(), file, text });
                break;
            }
        }
        new
    }

    /// `None` for a file without text.
    fn rules_text_of(&self, session: &Session, folder: &str, file: &str, in_use: usize) -> Option<String> {
        let room = self.room_for_rules(session).saturating_sub(in_use);
        let window = self.effective_budget(session).window_tokens;
        let most = (window / 20).min(MOST_TOKENS).min(room.saturating_sub(FRAME_TOKENS));
        let rules = rules_file(&self.workspace, file, folder, most.max(FEWEST_TOKENS), &|text| self.without_secrets(text))?;
        Some(if most < FEWEST_TOKENS || tokens(&rules) > room { only_named(file) } else { rules })
    }

    fn room_for_rules(&self, session: &Session) -> usize {
        (self.effective_budget(session).window_tokens / 10).min(MOST_TOGETHER)
    }

    /// The view with the rules under the results they came with. When the window turned out to be
    /// smaller than it was then, rules without room are only named.
    pub(super) fn with_folder_rules<'v>(&self, session: &Session, view: &'v [Message]) -> Cow<'v, [Message]> {
        let room = self.room_for_rules(session);
        let mut in_use = 0;
        let mut request = Cow::Borrowed(view);
        for rules in in_force(session).filter(|rules| !rules.text.is_empty()) {
            let Some(at) = place_in_view(session, view, rules.message) else { continue };
            let fits = in_use + tokens(&rules.text) <= room;
            let text = if fits { rules.text.clone() } else { only_named(&rules.file) };
            in_use += tokens(&text);
            if let Message::Tool { content, .. } = &mut request.to_mut()[at] {
                if !content.is_empty() {
                    let gap = if content.ends_with('\n') { "\n" } else { "\n\n" };
                    content.push_str(gap);
                }
                content.push_str(&text);
            }
        }
        request
    }
}

fn tokens(text: &str) -> usize {
    text.chars().count() / CHARS_PER_TOKEN
}

fn only_named(file: &str) -> String {
    format!("[eva: {file} holds the project's rules for its folder. Read it before you change something there.]")
}

impl Touch<'_> {
    /// Whether the result of this call is the whole rules file, or the model wrote it.
    fn shows(&self, workspace: &Workspace, rules: &Path) -> bool {
        let whole = match self.tool {
            "read_file" => ["start_line", "end_line"].iter().all(|line| self.args[*line].is_null()),
            tool => tool == "write_file",
        };
        let path = self.args["path"].as_str().unwrap_or_default();
        whole && !self.failed && workspace.resolve_existing(path).is_ok_and(|path| path == rules)
    }
}

/// `summary` for the person, naming the rules that were read.
pub(super) fn with_files_read(summary: String, rules: &[FolderRules]) -> String {
    let read: Vec<&str> =
        rules.iter().filter(|rules| rules.text.contains("</project_rules>")).map(|rules| rules.file.as_str()).collect();
    if read.is_empty() {
        return summary;
    }
    format!("{summary} (also read the rules in {})", read.join(" and "))
}

/// Those whose call no summary has replaced.
fn in_force(session: &Session) -> impl Iterator<Item = &FolderRules> {
    let summarized = session.latest_summary().map_or(0, |summary| summary.covers_through_message);
    session.folder_rules().iter().filter(move |rules| rules.message >= summarized)
}

/// Where a result of the session is in the view. The view ends with the same messages as the
/// session. It can hold more of them, because a call that was interrupted gets a result there.
fn place_in_view(session: &Session, view: &[Message], index: usize) -> Option<usize> {
    let Message::Tool { tool_call_id: id, .. } = session.messages().get(index)? else { return None };
    let last = view.len().checked_sub(session.messages().len() - index)?;
    view[..=last].iter().rposition(|m| matches!(m, Message::Tool { tool_call_id, .. } if tool_call_id == id))
}

/// The rules file `name` of a folder: its real place, and its path in the workspace. A link counts
/// when it leads to another rules file below the root of the workspace.
fn find(workspace: &Workspace, folder: &str, name: &str) -> Option<(PathBuf, String)> {
    let path = workspace.resolve_existing(&format!("{folder}/{name}")).ok()?;
    let is_rules = RULE_FILES.iter().any(|name| path.file_name().is_some_and(|file| file == *name));
    let file = workspace.display_path(&path);
    (is_rules && path.parent() != Some(workspace.root()) && can_be_named(&file)).then_some((path, file))
}

/// The folders below the root that lead to what a call touched, the outermost first.
fn touched_folders(workspace: &Workspace, touch: &Touch<'_>) -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    for path in touched_paths(workspace, touch) {
        // What is not there yet, or not any more, touches the folder it would be in.
        let Some(there) = path.ancestors().find_map(|path| workspace.resolve_existing(path.to_str()?).ok()) else {
            continue;
        };
        let folder = if there.is_dir() { there.as_path() } else { there.parent().unwrap_or(&there) };
        let Ok(inside) = folder.strip_prefix(workspace.root()) else { continue };
        let mut outer = PathBuf::new();
        for part in inside.components() {
            if holds_no_project_files(part.as_os_str()) {
                break;
            }
            outer.push(part);
            let name = workspace.display_path(&workspace.root().join(&outer));
            if can_be_named(&name) && !folders.contains(&name) {
                folders.push(name);
            }
        }
    }
    folders
}

/// The name of a folder is part of the text around the rules, so it must not be able to end it.
fn can_be_named(path: &str) -> bool {
    !path.contains(|c: char| c.is_control() || "\"<>[]".contains(c))
}

fn touched_paths(workspace: &Workspace, touch: &Touch<'_>) -> Vec<PathBuf> {
    let text = |key: &str| touch.args[key].as_str().unwrap_or_default().trim();
    if FILE_TOOLS.contains(&touch.tool) {
        return vec![PathBuf::from(text("path"))];
    }
    if touch.tool != "run_command" {
        return Vec::new();
    }
    let place = Path::new(text("cwd"));
    let args = touch.args["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let words = std::iter::once(text("program")).chain(args).flat_map(|arg| arg.split(ends_word));
    let mut paths = vec![place.to_path_buf()];
    let mut after_cd = false;
    for word in words.filter(|word| !word.is_empty()).take(MOST_WORDS) {
        if after_cd || word.contains(['/', '.']) {
            let word = Path::new(word);
            let inside = word.strip_prefix(workspace.root()).map(Path::to_path_buf).ok();
            paths.extend(inside.or_else(|| without_dots(&place.join(word))));
        }
        after_cd = matches!(word, "cd" | "pushd");
    }
    paths
}

/// A command can be one line for a shell, so a word also ends where the shell would end it.
fn ends_word(c: char) -> bool {
    c.is_whitespace() || "'\"`;|&()<>=".contains(c)
}

/// `web/../api` is `api`: the folder on the way is not touched, even when the rest is not there.
/// `None` for a path that leaves the workspace.
fn without_dots(path: &Path) -> Option<PathBuf> {
    path.components().try_fold(PathBuf::new(), |mut path, part| {
        match part {
            Component::ParentDir => path.pop().then_some(path),
            _ => {
                path.push(part);
                Some(path)
            }
        }
    })
}
