//! Caller-supplied skills merged with disk skill folders for on-demand reading via `read_skill`.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use eva_harness::{
    HarnessError, Message, Model, ModelReply, SkillRegistry, Tool, ToolContext, ToolKind,
    ToolOutput, ToolSpec,
};
use serde_json::{json, Value};

/// Callback that loads a skill's main text (`None`) or a companion file (`Some(rel_path)`).
pub type SkillReader = Arc<dyn Fn(Option<&str>) -> Result<String, String> + Send + Sync>;

/// A caller-supplied skill exposed to the model by name and one-line description, with its body
/// read only on demand when the model calls `read_skill`.
#[derive(Clone)]
pub struct SkillSource {
    pub name: String,
    pub description: String,
    pub read: SkillReader,
}

impl SkillSource {
    /// Construct a new caller-supplied skill with a lazy reader callback.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        read: impl Fn(Option<&str>) -> Result<String, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            read: Arc::new(read),
        }
    }
}

impl fmt::Debug for SkillSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkillSource")
            .field("name", &self.name)
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

/// Merged skill catalog combining caller-supplied [`SkillSource`]s and disk [`SkillRegistry`].
pub(crate) struct MergedSkills {
    extra: Vec<SkillSource>,
    disk: Arc<SkillRegistry>,
    prompt_entries: Vec<(String, String)>,
}

impl MergedSkills {
    pub fn new(extra_skills: Vec<SkillSource>, disk: SkillRegistry) -> Self {
        let mut seen = BTreeSet::new();
        let mut extra = Vec::new();
        let mut prompt_entries = Vec::new();

        for skill in extra_skills {
            let name = skill.name.trim().to_string();
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            let desc = one_line_description(&skill.description);
            prompt_entries.push((name.clone(), desc.clone()));
            extra.push(SkillSource {
                name,
                description: desc,
                read: skill.read,
            });
        }

        for meta in disk.skills() {
            if seen.insert(meta.name.clone()) {
                prompt_entries.push((meta.name.clone(), one_line_description(&meta.description)));
            }
        }

        Self {
            extra,
            disk: Arc::new(disk),
            prompt_entries,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prompt_entries.is_empty()
    }

    pub fn system_block(&self) -> Option<String> {
        if self.prompt_entries.is_empty() {
            return None;
        }
        let mut out = String::from(
            "Available skills (call `read_skill` with a skill name to read its instructions or companion files):\n",
        );
        for (name, desc) in &self.prompt_entries {
            if desc.is_empty() {
                out.push_str(&format!("- {name}\n"));
            } else {
                out.push_str(&format!("- {name}: {desc}\n"));
            }
        }
        Some(out.trim_end().to_string())
    }

    pub fn build_tool(&self) -> Box<dyn Tool> {
        Box::new(CombinedReadSkillTool {
            extra: self.extra.clone(),
            disk: Arc::clone(&self.disk),
            known_names: self
                .prompt_entries
                .iter()
                .map(|(n, _)| n.clone())
                .collect(),
        })
    }
}

fn one_line_description(raw: &str) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX: usize = 160;
    if collapsed.chars().count() <= MAX {
        collapsed
    } else {
        let prefix: String = collapsed.chars().take(MAX - 1).collect();
        format!("{}…", prefix.trim_end())
    }
}

struct CombinedReadSkillTool {
    extra: Vec<SkillSource>,
    disk: Arc<SkillRegistry>,
    known_names: Vec<String>,
}

impl Tool for CombinedReadSkillTool {
    fn name(&self) -> &str {
        "read_skill"
    }

    fn description(&self) -> &str {
        "Read a skill's SKILL.md instructions or a companion file inside that skill's folder."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Name of the skill to read."
                },
                "path": {
                    "type": "string",
                    "description": "Optional relative path to a file inside the skill folder (defaults to SKILL.md)."
                }
            },
            "required": ["name"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let name = args.get("name").and_then(Value::as_str).unwrap_or("?");
        format!("Opening the skill {name}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let name = match args.get("name").and_then(Value::as_str).map(str::trim) {
            Some(n) if !n.is_empty() => n,
            _ => return ToolOutput::err("missing 'name'"),
        };
        let rel_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty());

        if let Some(skill) = self.extra.iter().find(|s| s.name == name) {
            return match (skill.read)(rel_path) {
                Ok(content) => {
                    let body = truncate_to_limit(content, ctx.output_limit);
                    ToolOutput::ok(body, format!("Opened the skill {name}"))
                }
                Err(err) => ToolOutput::err(err),
            };
        }

        if self.disk.find(name).is_some() {
            return match self.disk.read_file(name, rel_path, ctx.output_limit) {
                Ok((content, summary)) => ToolOutput::ok(content, summary),
                Err(err) => ToolOutput::err(err),
            };
        }

        ToolOutput::err(format!(
            "Unknown skill '{name}'. Available skills: {}.",
            if self.known_names.is_empty() {
                "(none)".to_string()
            } else {
                self.known_names.join(", ")
            }
        ))
    }
}

fn truncate_to_limit(content: String, output_limit: usize) -> String {
    if content.len() <= output_limit {
        return content;
    }
    let mut end = output_limit;
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[... truncated to {output_limit} bytes of {} total ...]",
        &content[..end],
        content.len()
    )
}

/// Model adapter that injects the `Available skills` name/description list into the system message
/// whenever `read_skill` is offered in `tools`.
pub(crate) struct SkillPromptModel<'a> {
    inner: &'a dyn Model,
    skills_block: String,
}

impl<'a> SkillPromptModel<'a> {
    pub fn new(inner: &'a dyn Model, skills_block: String) -> Self {
        Self {
            inner,
            skills_block,
        }
    }

    fn augment_messages(&self, messages: &[Message], tools: &[ToolSpec]) -> Option<Vec<Message>> {
        if self.skills_block.is_empty() || !tools.iter().any(|t| t.name == "read_skill") {
            return None;
        }
        let mut out = messages.to_vec();
        if let Some(Message::System { content }) = out.first_mut() {
            if !content.contains(&self.skills_block) {
                if !content.is_empty() {
                    content.push_str("\n\n");
                }
                content.push_str(&self.skills_block);
            }
        } else {
            out.insert(0, Message::system(self.skills_block.clone()));
        }
        Some(out)
    }
}

impl Model for SkillPromptModel<'_> {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        if let Some(augmented) = self.augment_messages(messages, tools) {
            self.inner.complete(&augmented, tools, on_text)
        } else {
            self.inner.complete(messages, tools, on_text)
        }
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        if let Some(augmented) = self.augment_messages(messages, tools) {
            self.inner
                .complete_stream(&augmented, tools, cancel, on_text, on_thinking)
        } else {
            self.inner
                .complete_stream(messages, tools, cancel, on_text, on_thinking)
        }
    }
}
