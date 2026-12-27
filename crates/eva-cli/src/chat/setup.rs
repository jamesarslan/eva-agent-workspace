//! The card under a reply that prepared an agent or a routine. Eva creates nothing until the
//! person says yes.

use super::api::{encode, text, ChatApi, Refusal};
use crate::routines_cmd::{format_schedule_words, format_timestamp_local, next_times, parse_schedule_times, RoutineSchedule, When};
use chrono::{DateTime, Local};
use eva_tui::{Answer, Choice, Keys, Paint, Screen};
use serde_json::{json, Value};
use std::io::{self, Write};

/// Show the setup that belongs to a reply and do what the person chooses.
pub(super) fn offer<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    api: &dyn ChatApi,
    agent: &str,
    reply: i64,
) -> io::Result<()> {
    let path = format!("/api/agents/{}/suggestions", encode(agent));
    let here = [("X-Eva-Agent", "active")];
    let ask = |body: Value| api.call("POST", &path, &here, Some(&body));
    let list = match ask(json!({ "op": "list" })) {
        Ok(list) => list,
        Err(e) => return trouble(screen, &e),
    };
    let item = list.get("items").and_then(Value::as_array).into_iter().flatten().find(|i| {
        i.get("message").and_then(Value::as_i64) == Some(reply)
            && i.pointer("/draft/kind").and_then(Value::as_str) == Some("setup")
            && i.get("done").is_none_or(Value::is_null)
    });
    let Some(item) = item else { return Ok(()) };
    let mut plan = item.pointer("/draft/setup").cloned().unwrap_or(Value::Null);
    screen.lines(&card(item, &plan, screen.paint(), screen.columns()))?;
    loop {
        let routine = plan.get("routine").filter(|r| r.is_object());
        let changes = routine.is_some_and(|r| !text(r, "change").is_empty())
            || item.pointer("/preview/changes").and_then(Value::as_bool) == Some(true);
        let timed = routine.is_some_and(|r| {
            matches!(text(r, "schedule"), "daily" | "weekdays" | "weekly" | "monthly" | "once")
        });
        let mut choices = vec![('s', if changes { "Save the change" } else { "Set it up" })];
        if timed {
            choices.push(('c', "Change time"));
        }
        choices.push(('n', "Not now"));
        match screen.choose("Nothing has been created yet.", &choices, || None)? {
            Answer::Key('s') => break,
            Answer::Key('c') => change_time(screen, api, &mut plan)?,
            // The draft stays, so the web app can still offer it.
            _ => return screen.say("Not set up. You can still do it in the web app, under this reply.", Paint::dim),
        }
    }
    let mut body = json!({ "op": "apply", "id": item["id"] });
    if Some(&plan) != item.pointer("/draft/setup") {
        body["setup"] = plan;
    }
    match ask(body) {
        Ok(done) => {
            let rows = finished(&done, Local::now(), &api.base_url());
            screen.say(&rows[0], Paint::ok)?;
            screen.say(&rows[1..].join("\n"), Paint::dim)
        }
        Err(e) => trouble(screen, &e),
    }
}

fn trouble<K: Keys, W: Write>(screen: &mut Screen<K, W>, e: &Refusal) -> io::Result<()> {
    screen.say(&e.message, Paint::bad)
}

fn change_time<K: Keys, W: Write>(screen: &mut Screen<K, W>, api: &dyn ChatApi, plan: &mut Value) -> io::Result<()> {
    let mut question = "At what time? For example 7:30 or 6 pm.".to_string();
    loop {
        match screen.ask_line(&question, false)? {
            Choice::Made(answer) if answer.is_empty() => return Ok(()),
            Choice::Made(answer) => match parse_schedule_times(&answer, "this routine") {
                Ok(time) => {
                    plan["routine"]["time"] = json!(time);
                    let routine = &plan["routine"];
                    let said = schedule(routine).ok().and_then(|s| {
                        let here = [("X-Eva-Agent", "active")];
                        let said = api.call("POST", "/api/routines/custom/when", &here, Some(&json!(s))).ok()?;
                        serde_json::from_value::<When>(said).ok()
                    });
                    let words = said.as_ref().and_then(|w| w.words.clone()).unwrap_or_else(|| when(routine));
                    screen.say(&format!("{words}."), Paint::bold)?;
                    return match said.and_then(|w| next_times(&w.next, Local::now())) {
                        Some(next) => screen.say(&format!("Next: {next}"), Paint::dim),
                        None => Ok(()),
                    };
                }
                Err(why) => question = why,
            },
            Choice::Back | Choice::Interrupt => return Ok(()),
        }
    }
}

fn names(value: Option<&Value>) -> Vec<&str> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
}

fn list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// When a routine runs, in words. `place` is the routine before it or the folder it watches.
fn when_after(routine: &Value, place: &str) -> String {
    match text(routine, "schedule") {
        "after_routine" if !place.is_empty() => format!("After {place}"),
        "new_files" if !place.is_empty() => format!("When a file arrives, changes or is deleted in {place}"),
        _ => when(routine),
    }
}

fn schedule(routine: &Value) -> serde_json::Result<RoutineSchedule> {
    serde_json::from_value(json!({
        "kind": text(routine, "schedule"), "time": routine.get("time"), "hours": routine.get("hours"),
        "when": routine.get("when"), "on": routine.get("on"),
    }))
}

fn when(routine: &Value) -> String {
    match schedule(routine) {
        Ok(s) if s.kind == "manual" => "Only when you start it".into(),
        Ok(s) => format_schedule_words(&s),
        Err(_) => text(routine, "schedule").to_string(),
    }
}

/// What one agent of a card is and does.
fn facts<'a>(seen: &Value, plan: &Value) -> Vec<(&'a str, String, String)> {
    let who = plan.get("agent").filter(|a| a.is_object());
    let routine = plan.get("routine").filter(|r| r.is_object());
    let yes = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool) == Some(true);
    let mut facts: Vec<(&str, String, String)> = Vec::new();
    let new_agent = yes(seen, "new_agent");
    facts.push(match who {
        Some(who) if new_agent => {
            let role = text(who, "role");
            ("Who", text(who, "name").into(), if role.is_empty() { "A new agent".into() } else { role.into() })
        }
        _ => ("Who", text(seen, "agent").into(), "Your existing agent".into()),
    });
    let sites = routine.map(|r| names(r.get("sites"))).unwrap_or_default();
    if let Some(routine) = routine {
        let words = Some(text(seen, "words")).filter(|w| !w.is_empty()).map(str::to_owned);
        let time = words.unwrap_or_else(|| when_after(routine, text(seen, "place")));
        let time = if yes(routine, "paused") { "Paused".into() } else { time };
        let next: Vec<String> = names(seen.get("next")).into_iter().map(str::to_owned).collect();
        let note = match (text(routine, "schedule"), next_times(&next, Local::now())) {
            ("manual", _) => String::new(),
            (_, None) => "While Eva is running on this computer".into(),
            (_, Some(next)) => format!("Next: {next}. While Eva is running on this computer"),
        };
        facts.push(("When", time, note));
        let next = names(seen.get("hands_to"));
        if !next.is_empty() {
            facts.push(("Hands on", format!("Each result to {}", list(&next)), String::new()));
        }
        let folder = text(seen, "new_folder");
        if !folder.is_empty() {
            facts.push(("Folder", folder.into(), "Setting it up also adds this folder to your projects.".into()));
        }
        facts.push(("What", text(routine, "request").into(), String::new()));
        let reads: Vec<&str> = sites.iter().copied().chain(names(seen.get("apps"))).collect();
        if !reads.is_empty() {
            facts.push(("Reads", list(&reads), "It can open and read these. It cannot click, type, send or buy on a schedule.".into()));
        }
    }
    let screen = who.map_or("off", |w| text(w, "screen"));
    if sites.is_empty() && !matches!(screen, "off" | "") {
        let kind = if screen == "desktop" { "Its own Linux desktop" } else { "Its own browser" };
        facts.push(("Screen", kind.into(), "Separate from your everyday browser".into()));
    }
    let sign_in = names(plan.get("sign_in"));
    if !sign_in.is_empty() {
        facts.push(("You will", format!("Sign in to {}", list(&sign_in)), "Once, in the agent's own browser window. Eva never sees your password.".into()));
    }
    let connect = names(seen.get("connect"));
    if !connect.is_empty() {
        facts.push(("You will", format!("Connect {}", list(&connect)), String::new()));
    }
    if let Some(cap) = seen.get("capabilities").filter(|c| c.is_object()) {
        let note = text(cap, "note");
        if !note.is_empty() {
            if yes(cap, "warning") {
                facts.push(("Warning", note.into(), String::new()));
            } else {
                facts.push(("Note", String::new(), note.into()));
            }
        }
    }
    facts
}

fn card(item: &Value, plan: &Value, paint: Paint, columns: usize) -> Vec<String> {
    let seen = item.get("preview").unwrap_or(&Value::Null);
    let all = |v: &Value| v.get("team").and_then(Value::as_array).cloned().unwrap_or_default();
    let (team, previews) = (all(plan), all(seen));
    let order = seen.get("order").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64);
    let mut facts = if team.is_empty() { facts(seen, plan) } else { Vec::new() };
    for (member, seen) in order.filter_map(|at| team.get(at as usize).zip(previews.get(at as usize))) {
        facts.extend(self::facts(seen, member));
    }

    let mut rows = vec![paint.bold(&eva_tui::clip(
        item.pointer("/draft/title").and_then(Value::as_str).unwrap_or("Setup"),
        columns.saturating_sub(2),
    ))];
    const LABEL: usize = 10;
    let room = columns.saturating_sub(LABEL + 2).max(12);
    let mut last = "";
    for (label, value, note) in &facts {
        let main = if value.is_empty() {
            Vec::new()
        } else {
            let wrapped = eva_tui::wrap(value, room);
            if *label == "Warning" {
                wrapped.into_iter().map(|line| paint.warn(&line)).collect()
            } else {
                wrapped
            }
        };
        let notes = if note.is_empty() { Vec::new() } else { eva_tui::wrap(note, room) };
        let texts = main.into_iter().chain(notes.iter().map(|n| paint.dim(n)));
        for (n, row) in texts.enumerate() {
            let shown = if n == 0 && (last != *label || *label == "Who") { *label } else { "" };
            rows.push(format!("{}{row}", paint.dim(&eva_tui::pad(shown, LABEL))));
        }
        last = label;
    }
    let bar = paint.accent("│");
    rows.iter().map(|r| format!("{bar} {r}")).collect()
}

/// What was made and what is left to do.
fn finished(done: &Value, now: DateTime<Local>, web: &str) -> Vec<String> {
    if let Some(members) = done.get("members").and_then(Value::as_array) {
        // The line on how to talk to one agent is said once.
        let mut rows: Vec<String> = members
            .iter()
            .flat_map(|m| {
                let mut rows = finished(m, now, web);
                rows.pop();
                let after = m.pointer("/routine/after").and_then(Value::as_str).unwrap_or_default();
                if !after.is_empty() {
                    rows.retain(|r| !r.starts_with("Try it now"));
                    rows[0] = format!("Set up. {} starts when {after} has a result.", text(m.get("agent").unwrap_or(&Value::Null), "name"));
                }
                rows
            })
            .collect();
        rows.push("Talk to one of them: /agent and the name".into());
        return rows;
    }
    let agent = done.get("agent").unwrap_or(&Value::Null);
    let who = text(agent, "name");
    let routine = done.get("routine").filter(|r| r.is_object());
    let (sign_in, connect) = (names(done.get("sign_in")), names(done.get("connect")));
    let mut rows = vec![match routine {
        None => format!("{who} is ready."),
        Some(r) if r.get("enabled").and_then(Value::as_bool) == Some(false) => format!("{} is saved and paused.", text(r, "name")),
        Some(r) => match text(r, "next_run_at") {
            "" if !sign_in.is_empty() || !connect.is_empty() => {
                format!("Set up. {} waits for this and then starts by itself:", text(r, "name"))
            }
            "" => format!("Set up. {} is ready.", text(r, "name")),
            at => format!("Set up. {who} runs next {}.", format_timestamp_local(at, now, false)),
        },
    }];
    if !sign_in.is_empty() {
        rows.push(format!("Still to do: sign in to {}. Open {web}/#/agents and choose {who}.", list(&sign_in)));
    }
    if !connect.is_empty() {
        rows.push(format!("Still to do: connect {}. Open {web}/#/connections.", list(&connect)));
    }
    if let Some(id) = routine.map(|r| text(r, "id")).filter(|id| !id.is_empty()) {
        rows.push(format!("Try it now: eva routines run {id}"));
    }
    rows.push(format!("Talk to {who}: /agent {who}"));
    rows
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeEva;
    use super::*;
    use chrono::TimeZone;
    use eva_tui::testing::{key, line, Reader};

    /// Show the card and answer it. Returns what was asked for and what the screen said.
    fn answer(steps: Vec<(&'static str, Vec<eva_tui::Event>)>) -> (Vec<Value>, String) {
        let eva = FakeEva::new(false);
        let (mut screen, paper) = Reader::sit((60, 24), steps);
        offer(&mut screen, &eva, "eva", 9).unwrap();
        (eva.set_up(), paper.text())
    }

    #[test]
    fn a_new_time_is_part_of_what_is_set_up() {
        let (asked, seen) = answer(vec![("[c]", vec![key('c')]), ("At what time?", line("7:30")), ("[s]", vec![key('s')])]);
        assert_eq!(asked.len(), 1);
        assert_eq!((&asked[0]["op"], &asked[0]["id"]), (&json!("apply"), &json!("s_1")));
        assert_eq!(asked[0]["setup"]["routine"]["time"], "07:30");
        assert_eq!(seen.matches("Morning notes").count(), 1, "the card is shown once: {seen}");
        assert!(seen.contains("Weekdays at 07:30.") && seen.contains("Set up."), "{seen}");
    }

    #[test]
    fn not_now_sets_nothing_up() {
        let (asked, seen) = answer(vec![("[n]", vec![key('n')])]);
        assert!(asked.is_empty());
        assert!(seen.contains("Not set up."), "{seen}");
    }

    #[test]
    fn the_card_fits_a_narrow_terminal_and_names_every_part() {
        let item = json!({
            "id": "0123", "message": 7,
            "draft": { "kind": "setup", "title": "Morning news" },
            "preview": { "new_agent": true, "agent": "", "apps": [], "connect": ["Slack"] },
        });
        let plan = json!({
            "agent": { "name": "Reporter", "role": "Reads the news", "screen": "browser" },
            "routine": { "name": "News", "schedule": "daily", "time": "08:00", "sites": ["news.example.com"],
                "request": "Read the front page and write five short lines about what changed since yesterday." },
            "sign_in": ["mail.example.com"],
        });
        for columns in [30, 40, 60, 100] {
            let rows = card(&item, &plan, Paint::PLAIN, columns);
            assert!(rows.iter().all(|r| eva_tui::width(r) <= columns), "{columns}: {rows:#?}");
        }
        let all = card(&item, &plan, Paint::PLAIN, 100).join("\n");
        for part in ["Morning news", "Reporter", "Every day at 08:00", "news.example.com", "cannot click", "Sign in to mail.example.com", "Connect Slack"] {
            assert!(all.contains(part), "{part} in {all}");
        }
        // Eva's own words, with the next times.
        let mut item = item;
        item["preview"]["words"] = json!("On the first Monday of each month at 09:00");
        let at = |month, day| Local.with_ymd_and_hms(2027, month, day, 9, 0, 0).unwrap().to_rfc3339();
        item["preview"]["next"] = json!([at(1, 4), at(2, 1)]);
        let all = card(&item, &plan, Paint::PLAIN, 100).join("\n");
        assert!(all.contains("On the first Monday of each month at 09:00") && all.contains("Next: Mon, Jan 4 at 09:00 · Mon, Feb 1 at 09:00. While"), "{all}");
        // A single time is not said twice.
        item["preview"]["next"] = json!([at(1, 4)]);
        assert!(!card(&item, &plan, Paint::PLAIN, 100).join("\n").contains("Next"));
    }

    #[test]
    fn the_result_says_when_it_runs_and_what_is_left() {
        let now = Local.with_ymd_and_hms(2026, 12, 21, 20, 0, 0).unwrap();
        let next = Local.with_ymd_and_hms(2026, 12, 22, 7, 30, 0).unwrap().to_rfc3339();
        let done = json!({
            "agent": { "id": "reporter", "name": "Reporter" }, "connect": [], "sign_in": ["mail.example.com"],
            "routine": { "id": "news", "name": "News", "enabled": true, "next_run_at": next },
        });
        let rows = finished(&done, now, "http://127.0.0.1:4317");
        assert_eq!(rows[0], "Set up. Reporter runs next tomorrow at 07:30.");
        assert!(rows[1].contains("sign in to mail.example.com"));
        assert!(rows.iter().any(|r| r == "Try it now: eva routines run news"));
        let mut waiting = done;
        waiting["routine"]["next_run_at"] = Value::Null;
        assert_eq!(finished(&waiting, now, "")[0], "Set up. News waits for this and then starts by itself:");
    }

    #[test]
    fn a_team_is_one_card_with_the_first_agent_on_top() {
        let member = |name: &str, schedule: &str| json!({ "agent": { "name": name, "role": "Its job", "screen": "off" },
            "routine": { "name": name, "request": "Do it.", "schedule": schedule, "time": "07:30" } });
        let plan = json!({ "team": [member("Analyst", "after_routine"), member("Finder", "weekdays")] });
        let item = json!({ "draft": { "title": "Desk" }, "preview": { "order": [1, 0], "team": [
            { "new_agent": true, "place": "Finder", "hands_to": [], "apps": [], "connect": [] },
            { "new_agent": true, "place": null, "hands_to": ["Analyst"], "apps": [], "connect": [] } ] } });
        let rows = card(&item, &plan, Paint::PLAIN, 80);
        let at = |part: &str| rows.iter().position(|r| r.contains(part)).unwrap_or_else(|| panic!("{part}: {rows:#?}"));
        assert!(at("Finder") < at("Weekdays at 07:30") && at("Weekdays at 07:30") < at("Each result to Analyst"));
        assert!(at("Each result to Analyst") < at("After Finder"));
        let done = json!({ "members": [
            { "agent": { "name": "Finder" }, "sign_in": [], "connect": [], "routine": { "id": "f", "name": "Finder", "enabled": true } },
            { "agent": { "name": "Analyst" }, "sign_in": [], "connect": [], "routine": { "id": "a", "name": "Analyst", "enabled": true, "after": "Finder" } } ] });
        let said = finished(&done, Local::now(), "");
        assert!(said.contains(&"Set up. Analyst starts when Finder has a result.".to_string()), "{said:?}");
        assert!(said.contains(&"Try it now: eva routines run f".to_string()) && !said.iter().any(|r| r.ends_with("run a")), "{said:?}");
    }
}
