//! Portable Work plans describe tasks only. Parsing them never resolves a
//! local account, switches a trust setting or dispatches work.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const GUIDE: &str = include_str!("../skills/eva-team/SKILL.md");
pub const DESCRIPTION:&str="Draft one to four independent jobs for review in Eva. Return the resulting /team line to the user. This does not read a workspace or start any jobs. Use only supplied project, agent and preset names. Leave unknowns empty. Never include credentials.";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub purpose: String,
    pub task: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub preset: String,
    /// Select a named role in OMP even if the account must be chosen locally.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runner: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    title: String,
    jobs: Vec<Job>,
}

fn plain(value: &str, limit: usize, lines: bool) -> bool {
    value.len() <= limit
        && !value.chars().any(|c| {
            c.is_control() && !(lines && matches!(c, '\n' | '\r' | '\t'))
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

impl Job {
    pub fn valid(&self) -> bool {
        !self.task.trim().is_empty()
            && !self.purpose.trim().is_empty()
            && plain(&self.task, 3200, true)
            && plain(&self.purpose, 96, false)
            && plain(&self.project, 256, false)
            && plain(&self.agent, 100, false)
            && plain(&self.preset, 192, false)
            && (self.runner.is_empty() || self.runner == "omp" && !self.agent.trim().is_empty())
    }
}

pub fn schema() -> Value {
    let field = |length| json!({"type":"string","maxLength":length});
    json!({"type":"object","properties":{"title":field(140),"jobs":{"type":"array","minItems":1,"maxItems":4,
        "items":{"type":"object","properties":{"purpose":field(96),"task":field(3200),"project":field(256),"agent":field(100),"preset":field(192),
        "runner":{"type":"string","enum":["omp"],"description":"Use omp when a named specialist should work via OMP. Otherwise omit this field."}},
        "required":["purpose","task"],"additionalProperties":false}}},
        "required":["title","jobs"],"additionalProperties":false})
}

pub fn command(args: Value) -> Result<String, &'static str> {
    let plan: Plan = serde_json::from_value(args).map_err(|_| {
        "Provide a title and jobs with purpose, task and optional project, agent and preset."
    })?;
    if plan.title.trim().is_empty()
        || !plain(&plan.title, 140, false)
        || !(1..=4).contains(&plan.jobs.len())
        || !plan.jobs.iter().all(Job::valid)
    {
        return Err(
            "Provide a short title and one to four jobs. Keep each task under 3,200 bytes.",
        );
    }
    for job in &plan.jobs {
        let preset = job.preset.trim().to_ascii_lowercase();
        if job.project.contains(['\\', '/'])
            || ["lane:", "account:", "shared:", "mc_", "adc_"]
                .iter()
                .any(|key| preset.starts_with(key))
        {
            return Err(
                "Use project and preset names only. Leave paths and local account identifiers out.",
            );
        }
    }
    let line = format!(
        "/team {}",
        json!({"format":"eva-work-1","title":plan.title,"jobs":plan.jobs})
    );
    if line.len() > 32768 {
        return Err("Shorten the plan to fit in 32 KB.");
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_runner_omits_empty_enum_values_rejected_by_vertex() {
        let item = &schema()["properties"]["jobs"]["items"];
        assert_eq!(item["properties"]["runner"]["enum"], json!(["omp"]));
        assert!(!item["required"]
            .as_array()
            .unwrap()
            .contains(&json!("runner")));
    }
    #[test]
    fn only_task_details_can_be_transferred() {
        let job =
            json!({"purpose":"Check", "task":"Line 1\nLine 2", "agent":"OMP","project":"Example"});
        let value = |job: Value| json!({"title":"Two things","jobs":[job]});
        let s = command(value(job.clone())).unwrap();
        assert_eq!(s.lines().count(), 1);
        let plan: Value = serde_json::from_str(s.strip_prefix("/team ").unwrap()).unwrap();
        assert_eq!(plan["format"], "eva-work-1");
        assert_eq!(plan["jobs"][0]["task"], "Line 1\nLine 2");
        assert!(command(json!({"title":"Too many","jobs":vec![job.clone();5]})).is_err());
        for (key, bad) in [
            ("preset", "lane:example"),
            ("preset", " ACCOUNT:test"),
            ("project", "/home/user"),
            ("project", "C:\\Project"),
        ] {
            let mut j = job.clone();
            j[key] = Value::from(bad);
            assert!(command(value(j)).is_err());
        }
        let mut specialist = job.clone();
        specialist["agent"] = json!("Clerk");
        specialist["runner"] = json!("omp");
        assert!(command(value(specialist))
            .unwrap()
            .contains("\"runner\":\"omp\""));
        for key in [
            "agent_id", "trust", "plugins", "account", "ticket", "machine", "command", "runner",
        ] {
            let mut j = job.clone();
            j[key] = Value::from("anything");
            assert!(command(value(j)).is_err());
        }
        let mut j = job;
        j["task"] = Value::from("a\u{202e}");
        assert!(command(value(j)).is_err());
    }
}
