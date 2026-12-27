//! `eva work copies`: the separate project folders of Work sessions, and tidying them.

use clap::{Subcommand, ValueEnum};

use super::{
    emit_error, encode_segment, io, json, map_work_error, out_line, plural, print_json, str_of, ExitCode, Value, WorkApi,
};
use crate::format_bytes;

const PATH: &str = "/api/local/work-copies";

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum CopiesAction {
    /// Remove one copy by its id, or every finished one with `--finished`.
    Remove {
        /// The id from the list.
        #[arg(required_unless_present = "finished")]
        id: Option<String>,
        /// Remove every copy that is finished. `undo` can bring them back.
        #[arg(long, conflicts_with = "id")]
        finished: bool,
        /// Remove the copy although it is not finished. What is only in it is lost.
        #[arg(long, short = 'y', conflicts_with = "finished")]
        yes: bool,
    },
    /// Bring a removed copy back at its last commit, while Git still has that commit.
    Undo {
        /// The id from the list.
        id: String,
    },
    /// Show or choose what happens with finished copies.
    Cleanup {
        mode: Option<CleanupMode>,
        /// With `auto`: days after the session ended (0 to 365).
        #[arg(long)]
        days: Option<u32>,
        /// Also delete the merged local branch that the session made.
        #[arg(long, value_name = "YES|NO", value_parser = clap::builder::BoolishValueParser::new())]
        branches: Option<bool>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum CleanupMode {
    /// Finished copies stay and are not mentioned.
    Off,
    /// Eva says which copies are finished, and you remove them.
    Ask,
    /// Eva removes finished copies by itself.
    Auto,
}

pub(super) fn run(api: &dyn WorkApi, action: Option<CopiesAction>, pulls: bool, json: bool) -> io::Result<ExitCode> {
    let done = match action {
        None => list(api, pulls, json),
        Some(CopiesAction::Remove { id: Some(id), yes, .. }) => remove_one(api, &id, pulls, yes, json),
        Some(CopiesAction::Remove { .. }) => remove_finished(api, None, pulls, json),
        Some(CopiesAction::Undo { id }) => undo(api, &id, json),
        Some(CopiesAction::Cleanup { mode, days, branches }) => cleanup(api, mode, days, branches, json),
    };
    done.unwrap_or_else(|text| emit_error(&text, json, 1))
}

type Done = Result<io::Result<ExitCode>, String>;

fn read(api: &dyn WorkApi, pulls: bool) -> Result<Value, String> {
    let path = if pulls { format!("{PATH}?pulls=true") } else { PATH.to_string() };
    api.get_json(&path).map_err(map_work_error)
}

fn say(lines: &[String]) -> io::Result<ExitCode> {
    for line in lines {
        out_line(line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn items<'a>(body: &'a Value, name: &str) -> &'a [Value] {
    body[name].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn day(text: &str) -> &str {
    text.get(..10).unwrap_or(text)
}

fn setting_text(setting: &Value) -> String {
    let branch = if setting["remove_branch"] == true { ", with the merged branch the session made" } else { "" };
    match (str_of(setting, &["mode"]), setting["days"].as_u64().unwrap_or_default()) {
        ("off", _) => "off: finished copies stay".into(),
        ("auto", 0) => format!("auto: Eva removes a finished copy when its session ends{branch}"),
        ("auto", days) => format!("auto: Eva removes a finished copy {} after its session ended{branch}", plural(days as usize, "day", "days")),
        _ => format!("ask: you remove finished copies{branch}"),
    }
}

fn copy_lines(copy: &Value) -> [String; 2] {
    let state = match str_of(copy, &["state"]) {
        "in_use" => "in use",
        "other" => "not from Eva",
        other => other,
    };
    let size = copy["size_bytes"].as_u64().map(format_bytes);
    let ended = str_of(copy, &["ended_at"]);
    let facts = [
        str_of(copy, &["project_name"]).to_string(),
        str_of(copy, &["branch"]).to_string(),
        size.unwrap_or_default(),
        if ended.is_empty() { String::new() } else { format!("ended {}", day(ended)) },
    ];
    let facts: Vec<&str> = facts.iter().map(String::as_str).filter(|f| !f.is_empty()).collect();
    let name = [str_of(copy, &["id"]), str_of(copy, &["title"])].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join("  ");
    [format!("  [{state}] {name}"), format!("      {}. {}", facts.join(", "), str_of(copy, &["why"]))]
}

fn list(api: &dyn WorkApi, pulls: bool, json: bool) -> Done {
    let body = read(api, pulls)?;
    if json {
        return Ok(print_json(&body));
    }
    let (copies, others, removed) = (items(&body, "copies"), items(&body, "others"), items(&body, "removed"));
    let mut lines = vec![match copies.len() {
        0 => "Eva has no work copies on this computer.".to_string(),
        n => format!("{}, {}.", plural(n, "work copy", "work copies"), format_bytes(body["total_bytes"].as_u64().unwrap_or_default())),
    }];
    lines.extend(copies.iter().chain(others).flat_map(copy_lines));
    if let Some(count) = body["finished"]["count"].as_u64().filter(|n| *n > 0) {
        let freed = format_bytes(body["finished"]["bytes"].as_u64().unwrap_or_default());
        lines.push(format!("{count} finished ({freed}). Remove them with: eva work copies remove --finished"));
    }
    let back: Vec<&Value> = removed.iter().filter(|gone| gone["can_undo"] == true).collect();
    if !back.is_empty() {
        lines.push("Removed. Bring one back with: eva work copies undo <ID>".into());
        lines.extend(back.iter().map(|gone| {
            format!("  {}  {} (removed {})", str_of(gone, &["id"]), str_of(gone, &["title"]), day(str_of(gone, &["removed_at"])))
        }));
    }
    lines.push(format!("Clean up is {}.", setting_text(&body["cleanup"])));
    Ok(say(&lines))
}

/// Remove finished copies. `only` limits it to one of them.
fn remove_finished(api: &dyn WorkApi, only: Option<&str>, pulls: bool, json: bool) -> Done {
    let ids: Vec<String> = match only {
        Some(id) => vec![id.to_string()],
        None => {
            let body = read(api, pulls)?;
            let finished = items(&body, "copies").iter().filter(|c| c["state"] == "finished");
            finished.map(|c| str_of(c, &["id"]).to_string()).collect()
        }
    };
    if ids.is_empty() && !json {
        return Ok(say(&["No work copy is finished. See why with: eva work copies".into()]));
    }
    let done = api
        .post_json(&format!("{PATH}/remove-finished"), &json!({ "ids": ids, "pulls": pulls }))
        .map_err(map_work_error)?;
    if json {
        return Ok(print_json(&done));
    }
    let (removed, kept) = (items(&done, "removed"), items(&done, "kept"));
    let mut lines = vec![format!(
        "Removed {} and freed {}.",
        plural(removed.len(), "work copy", "work copies"),
        format_bytes(done["freed_bytes"].as_u64().unwrap_or_default())
    )];
    lines.extend(kept.iter().map(|k| format!("  {} stays: {}", str_of(k, &["id"]), str_of(k, &["reason"]))));
    if !removed.is_empty() {
        lines.push("Bring one back with: eva work copies undo <ID>".into());
    }
    Ok(say(&lines))
}

fn remove_one(api: &dyn WorkApi, id: &str, pulls: bool, yes: bool, json: bool) -> Done {
    let body = read(api, pulls)?;
    let Some(copy) = items(&body, "copies").iter().find(|c| str_of(c, &["id"]) == id) else {
        return Err(format!("Eva has no work copy {id}. See them with: eva work copies"));
    };
    if copy["state"] == "finished" {
        return remove_finished(api, Some(id), pulls, json);
    }
    let why = str_of(copy, &["why"]);
    if copy["state"] == "in_use" {
        return Err(format!("{why} End the session or stop the program first."));
    }
    if !yes {
        let lost = if copy["reason"].is_null() { "Its commits stay in the project." } else { "What is only in this folder would be lost." };
        return Err(format!("{why} {lost} Run it again with --yes to remove it anyway."));
    }
    let path = format!("{PATH}/{}/remove", encode_segment(id));
    let done = api.post_json(&path, &json!({ "stamp": copy["stamp"] })).map_err(map_work_error)?;
    Ok(if json { print_json(&done) } else { say(&[format!("Removed work copy {id}.")]) })
}

fn undo(api: &dyn WorkApi, id: &str, json: bool) -> Done {
    let path = format!("{PATH}/{}/undo", encode_segment(id));
    let done = api.post_json(&path, &json!({})).map_err(map_work_error)?;
    Ok(if json { print_json(&done) } else { say(&[str_of(&done, &["text"]).to_string()]) })
}

fn cleanup(api: &dyn WorkApi, mode: Option<CleanupMode>, days: Option<u32>, branches: Option<bool>, json: bool) -> Done {
    let path = format!("{PATH}/cleanup");
    let mut setting = api.get_json(&path).map_err(map_work_error)?;
    let changes = mode.is_some() || days.is_some() || branches.is_some();
    if changes {
        if let Some(mode) = mode.and_then(|mode| mode.to_possible_value()) {
            setting["mode"] = json!(mode.get_name());
        }
        if let Some(days) = days {
            setting["days"] = json!(days);
        }
        if let Some(branches) = branches {
            setting["remove_branch"] = json!(branches);
        }
        setting = api.post_json(&path, &setting).map_err(map_work_error)?;
    }
    let now = if changes { "is now" } else { "is" };
    Ok(if json { print_json(&setting) } else { say(&[format!("Clean up {now} {}.", setting_text(&setting))]) })
}
