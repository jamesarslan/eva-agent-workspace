//! Reading what a model sends to `set_up`. Models fill in every field, invent some and put
//! others one level too high. What is clear is put where it belongs. For the rest the answer
//! names the field, says what is wrong and shows a call that works.
use super::setup::Setup;
use crate::custom_routines::days;
use serde_json::{json, Map, Value};
use std::sync::Mutex;

mod team;

/// A call that works, for the answer to one that does not.
pub(super) const EXAMPLE: &str = r#"{"title":"Morning brief","agent":{"name":"Brief writer"},"routine":{"name":"Morning brief","request":"Read my mail and list what needs an answer.","schedule":"weekdays","sites":["mail.google.com"],"time":"07:30"},"sign_in":["mail.google.com"]}"#;

/// The same for agents that work together.
// llama.cpp only lets a model write the fields of an inner object in one order: the required ones
// and then the others from A to Z. So the examples keep that order, and a field that belongs after
// `schedule` has a name that comes after it.
pub(super) const TEAM: &str = r#"{"title":"Tender desk","team":[{"name":"Tender scout","request":"Search the web for new tenders for road works. List each with its link.","role":"Finds new tenders","schedule":"weekdays","time":"07:30"},{"name":"Tender analyst","request":"Check the tenders you are given and say which are worth an offer.","role":"Checks each tender","schedule":"after_routine","starts_after":"Tender scout"}]}"#;
pub(super) const AFTER: &str = r#""schedule":"after_routine","starts_after":"Tender scout""#;

/// What is wrong with a plan. A person reads the text on the card. A model also gets the field
/// and an example.
#[derive(Debug)]
pub(crate) struct Wrong {
    pub field: &'static str,
    pub text: String,
    pub example: &'static str,
}

impl Wrong {
    pub fn new(field: &'static str, text: impl Into<String>, example: &'static str) -> Self {
        Self { field, text: text.into(), example }
    }
    pub fn for_model(&self) -> String {
        let field = if self.field.is_empty() { String::new() } else { format!("{}: ", self.field) };
        let example = if self.example.is_empty() { String::new() } else { format!(" Example: {}", self.example) };
        format!("{field}{}{example}", self.text)
    }
}

impl From<Wrong> for String {
    fn from(wrong: Wrong) -> Self {
        wrong.text
    }
}

impl From<String> for Wrong {
    fn from(text: String) -> Self {
        Self::new("", text, "")
    }
}

impl From<&str> for Wrong {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// What the last wrong call was told, so the same mistake is not answered the same way twice.
#[derive(Default)]
pub(crate) struct LastWrong(Mutex<String>);

impl LastWrong {
    /// The answer to a wrong call. `form` is a call that works.
    pub fn told(&self, wrong: String, form: &str) -> String {
        let Ok(mut last) = self.0.lock() else { return wrong };
        if *last == wrong {
            return format!("The same mistake again: {wrong}\nDo not send it a third time. Copy this form and change only the texts: {form}\nIf something is not known, leave the field out or ask the person one short question.");
        }
        last.clone_from(&wrong);
        wrong
    }
}

const AGENT: [&str; 5] = ["name", "role", "instructions", "screen", "model"];
const ROUTINE: [&str; 17] = [
    "change", "name", "request", "schedule", "time", "on", "after", "page", "folder", "hours", "when", "sites", "browser", "apps",
    "paused", "model", "sign_in",
];
/// Other words for the same field of a routine.
const SAME: [(&str, &str); 16] = [
    ("use_model", "model"),
    ("starts_after", "after"),
    ("follows", "after"),
    ("after_agent", "after"),
    ("after_routine", "after"),
    ("url", "page"),
    ("watch_page", "page"),
    ("watch_folder", "folder"),
    ("date", "on"),
    ("day", "on"),
    ("days", "on"),
    ("prompt", "request"),
    ("instructions", "request"),
    ("task", "request"),
    ("kind", "schedule"),
    ("connected_apps", "apps"),
];
const LISTS: [&str; 3] = ["sites", "apps", "sign_in"];

/// The plan in these arguments, without its title.
pub(super) fn read(mut args: Value) -> Result<Setup, Wrong> {
    drop_empty(&mut args);
    match team::members(&mut args)? {
        Some(members) => team::read(members),
        None => read_one(args),
    }
}

fn read_one(mut args: Value) -> Result<Setup, Wrong> {
    let Some(map) = args.as_object_mut() else {
        return Err(Wrong::new("", "Send one object with agent, routine or both, or with team.", EXAMPLE));
    };
    // A routine written without its own object.
    let loose: Vec<String> = map
        .keys()
        .filter(|k| !matches!(k.as_str(), "agent" | "routine" | "sign_in"))
        .filter(|k| ROUTINE.contains(&k.as_str()) || SAME.iter().any(|(other, _)| other == k))
        .cloned()
        .collect();
    if !loose.is_empty() {
        let mut moved: Vec<(String, Value)> = loose.iter().filter_map(|k| map.remove_entry(k)).collect();
        if let Some(routine) = map.entry("routine").or_insert_with(|| json!({})).as_object_mut() {
            moved.retain(|(key, _)| !routine.contains_key(key));
            routine.extend(moved);
        }
    }
    if let Some(name) = map.get("agent").and_then(Value::as_str).map(str::to_owned) {
        map.insert("agent".into(), json!({"name": name}));
    }
    let mut agent = None;
    if let Some(routine) = map.get_mut("routine").and_then(Value::as_object_mut) {
        agent = routine.remove("agent");
        tidy_routine(routine)?;
    }
    let sign_in = map.get_mut("routine").and_then(|r| r.as_object_mut()?.remove("sign_in"));
    if let Some(sites) = sign_in {
        map.entry("sign_in").or_insert(sites);
    }
    if let Some(name) = agent.as_ref().and_then(|a| a.as_str().or_else(|| a["name"].as_str())) {
        map.entry("agent").or_insert_with(|| json!({"name": name}));
    }
    if let Some(sites) = map.get_mut("sign_in") {
        one_text_as_list(sites);
    }
    known(map, "", &["agent", "routine", "sign_in"])?;
    for (key, fields) in [("agent", &AGENT[..]), ("routine", &ROUTINE[..16])] {
        match map.get(key) {
            Some(Value::Object(inner)) => known(inner, key, fields)?,
            Some(_) => return Err(Wrong::new("", format!("{key} is an object with {}.", names(fields)), EXAMPLE)),
            None => (),
        }
    }
    left_out(&args)?;
    let strict = strict_schema();
    eva_harness::schema::validate(&strict, &args).map_err(|why| Wrong::new("", format!("{why}."), EXAMPLE))?;
    serde_json::from_value(args).map_err(|why| Wrong::new("", format!("{why}."), EXAMPLE))
}

/// What small models forget in a new routine. Both are named at once, so it takes one more call
/// and not two.
fn left_out(args: &Value) -> Result<(), Wrong> {
    let routine = &args["routine"];
    let empty = |v: &Value| v.is_null() || v.as_str().is_some_and(str::is_empty) || v.as_array().is_some_and(Vec::is_empty);
    if !routine.is_object() || !empty(&routine["change"]) {
        return Ok(());
    }
    // A browser without a site to read is a sign that the site was forgotten.
    let blind = args["agent"]["screen"] == "browser"
        && [&routine["sites"], &routine["apps"], &args["sign_in"]].into_iter().all(empty);
    let sites = "The agent gets a browser, but this routine names no site or app, so it could read nothing. List its sites, or leave out agent.screen.";
    match (empty(&routine["request"]), blind) {
        (true, false) => Err(Wrong::new("routine.request", "It is missing. Say what the routine does on every run.", EXAMPLE)),
        (true, true) => {
            let text = format!("It is missing. Say what the routine does on every run. Also routine.sites: {sites}");
            Err(Wrong::new("routine.request", text, EXAMPLE))
        }
        (false, true) => Err(Wrong::new("routine.sites", sites, r#""sites":["app.slack.com"],"sign_in":["slack.com"]"#)),
        _ => Ok(()),
    }
}

/// Null means that a field is not given, also for one that does not exist.
fn drop_empty(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(drop_empty);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_empty),
        _ => (),
    }
}

fn names(fields: &[&str]) -> String {
    fields.iter().map(|f| offered(f)).collect::<Vec<_>>().join(", ")
}

/// The name of a field in the form that the model sees.
fn offered(field: &str) -> &str {
    match field {
        "after" => "starts_after",
        "page" => "watch_page",
        "folder" => "watch_folder",
        "model" => "use_model",
        field => field,
    }
}

fn known(map: &Map<String, Value>, place: &str, fields: &[&str]) -> Result<(), Wrong> {
    let Some(name) = map.keys().find(|k| !fields.contains(&k.as_str())) else { return Ok(()) };
    let (name, place) = if place.is_empty() {
        (name.clone(), "set_up")
    } else {
        (format!("{place}.{name}"), place)
    };
    Err(Wrong::new("", format!("{name} does not exist. {place} takes only {}. Leave it out.", names(fields)), EXAMPLE))
}

fn one_text_as_list(value: &mut Value) {
    if let Some(text) = value.as_str() {
        *value = text.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    }
}

fn tidy_routine(routine: &mut Map<String, Value>) -> Result<(), Wrong> {
    for (other, name) in SAME {
        if let Some(value) = routine.remove(other) {
            routine.entry(name).or_insert(value);
        }
    }
    for list in LISTS {
        if let Some(value) = routine.get_mut(list) {
            one_text_as_list(value);
        }
    }
    // Several days or times as a list, and "on":15 for a day of the month.
    for key in ["on", "time"] {
        let Some(value) = routine.get_mut(key) else { continue };
        let word = |v: &Value| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()));
        if let Some(words) = value.as_array().map(|l| l.iter().filter_map(word).collect::<Vec<_>>().join(",")).or_else(|| word(value)) {
            *value = json!(words);
        }
    }
    if let Some(hours) = routine.get("hours").and_then(Value::as_str).and_then(|h| h.trim().parse::<u32>().ok()) {
        routine.insert("hours".into(), json!(hours));
    }
    // "2026-12-24", "2026-12-24 15:00" or "2026-12-24T15:00:00" where only the time belongs.
    let time = routine.get("time").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let (date, rest) = time.split_at_checked(10).unwrap_or(("", &time));
    if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok() {
        let rest = rest.trim_start_matches(['T', ' ']);
        let clock: String = rest.chars().take(5).collect();
        routine.entry("on").or_insert_with(|| json!(date));
        routine.insert("time".into(), json!(clock));
    }
    start(routine)?;
    several_times(routine);
    Ok(())
}

/// "Every 3 hours from 09:00 to 18:00" is a day with several times, however a model writes it.
fn several_times(routine: &mut Map<String, Value>) {
    let time = routine.get("time").and_then(Value::as_str).unwrap_or_default().to_owned();
    let hours = routine.get("hours").and_then(Value::as_u64).and_then(|h| u32::try_from(h).ok()).filter(|h| *h > 0);
    let window = hours.and_then(|hours| days::window(&time, hours));
    let kind = routine.get("schedule").and_then(Value::as_str).unwrap_or_default();
    if window.is_none() && !(kind == "every_hours" && time.contains(',')) {
        return;
    }
    if kind == "every_hours" {
        routine.insert("schedule".into(), json!("daily"));
    }
    routine.insert("time".into(), json!(window.unwrap_or(time)));
    routine.remove("hours");
}

/// What starts the routine besides a time. Its three fields are one in a saved plan.
fn start(routine: &mut Map<String, Value>) -> Result<(), Wrong> {
    let mut said = |key: &str| {
        let value = routine.remove(key)?;
        let one = value.as_array().and_then(|l| l.first()).cloned().unwrap_or(value);
        one.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let (after, page, folder) = (said("after"), said("page"), said("folder"));
    let word = routine.get("schedule").and_then(Value::as_str).unwrap_or_default().trim().to_lowercase().replace([' ', '-'], "_");
    let kind = match word.as_str() {
        "after_work_run" | "after_a_work_run" => "after_run",
        "after" | "after_agent" | "after_previous" | "after_another_routine" => "after_routine",
        "page" | "page_change" | "watch_page" | "on_page_change" => "page_changes",
        "folder" | "file" | "new_file" | "watch_folder" | "on_new_file" | "folder_changes" => "new_files",
        "every_day" => "daily",
        "every_month" => "monthly",
        "weekday" | "every_weekday" => "weekdays",
        "hourly" | "every_hour" => {
            routine.entry("hours").or_insert_with(|| json!(1));
            "every_hours"
        }
        kind => kind,
    };
    let timed = matches!(kind, "daily" | "weekdays" | "weekly" | "monthly" | "once" | "every_hours");
    // "when" holds how a Work run ended. A name in it means another routine.
    let named = routine.get("when").and_then(Value::as_str).map(str::to_owned);
    let named = named.filter(|w| !w.trim().is_empty() && !matches!(w.trim(), "any" | "failed" | "done"));
    let after = after.or_else(|| {
        let after = named.filter(|_| matches!(kind, "after_run" | "after_routine" | ""))?;
        routine.remove("when");
        Some(after)
    });
    let (kind, on) = match (after, page, folder) {
        (Some(after), ..) => ("after_routine", after),
        (_, Some(page), _) if !timed => ("page_changes", page),
        (_, Some(page), _) => {
            // A routine with a time reads the page by itself. An address alone is no request.
            let request = routine.get("request").and_then(Value::as_str).unwrap_or_default();
            if !request.trim().is_empty() && !request.contains(&page) {
                let request = format!("{request}\nPage: {page}");
                routine.insert("request".into(), json!(request.trim()));
            }
            (kind, String::new())
        }
        (.., Some(_)) if timed => {
            return Err(Wrong::new(
                "routine.watch_folder",
                "A routine with a time cannot read a folder. Use watch_folder without a time to start it when files arrive there, or leave it out.",
                r#""schedule":"new_files","watch_folder":"~/inbox""#,
            ));
        }
        (.., Some(folder)) => ("new_files", folder),
        _ => (kind, String::new()),
    };
    if !on.is_empty() {
        routine.insert("on".into(), json!(on));
    }
    if !kind.is_empty() {
        routine.insert("schedule".into(), json!(kind));
    }
    Ok(())
}

fn text(note: &str) -> Value {
    json!({"type":"string","description":note})
}
fn list(note: &str) -> Value {
    json!({"type":"array","items":{"type":"string"},"maxItems":8,"description":note})
}

/// What the model is offered. The kinds of the values are checked here, the rest in `read`, so
/// one invented field does not cost a whole call.
pub(super) fn schema() -> Value {
    let mut schema = one_schema();
    schema["properties"]["team"] = team::schema();
    schema
}

const KINDS: [&str; 11] =
    ["daily", "weekdays", "weekly", "monthly", "once", "every_hours", "after_routine", "page_changes", "new_files", "after_work_run", "manual"];
const MODEL: &str = "Only when the person named a model or its level, in their words, such as Gemini 4 Neon high.";

fn one_schema() -> Value {
    json!({"type":"object","properties":{
        "title":text("What this sets up, in a few words"),
        "agent":{"type":"object","description":"One agent. Leave out to use the current one. For two or more, use team.","properties":{
            "name":text("Short friendly name"),
            "role":text("One line about its job"),
            "instructions":text("How it should work and write. For an existing agent, leave out to keep them, or give the full new text with every rule that stays."),
            "screen":{"type":"string","enum":["off","browser","desktop"],"description":"browser gives it its own private browser. desktop needs Linux."},
            "use_model":text(MODEL)}},
        "routine":{"type":"object","properties":{
            "change":text("Name of a saved routine to change. Leave out for a new one."),
            "name":text("Short name"),
            "request":text("What to do on every run, written as an instruction. It can use the web, sites, apps and its own earlier answers. It cannot read project folders, files on this computer or Git history. For a change, leave out to keep it."),
            "schedule":{"type":"string","enum":KINDS,"description":"after_routine: when another agent or routine has a result, which it is then given. after_work_run: only when a coding run in Work ends, never for another agent."},
            "time":text("HH:MM, 24-hour local time, for daily, weekdays, weekly, monthly and once. Several times a day: 09:00,12:00,15:00."),
            "on":text("Days for weekly, such as mon,thu. Every second week: fri every 2 weeks. Days for monthly: first mon, last fri, 1,15 or last day. The date for once, such as 2026-12-24."),
            "starts_after":text("For after_routine: the name of the agent or routine before it."),
            "watch_page":text("For page_changes: the public https page that Eva watches. The routine gets what is new there."),
            "watch_folder":text("For new_files: the folder that Eva watches for new, changed and deleted files. The name of a project folder, or a path such as ~/inbox. The routine gets the names of the new files, and the text of text files."),
            "hours":{"type":"integer","minimum":1,"maximum":168,"description":"For every_hours, day and night, and how often to look for page_changes"},
            "when":{"type":"string","enum":["any","failed","done"],"description":"For after_work_run"},
            "sites":list("Sites it reads with the person's account, such as mail.google.com. A routine with such a site cannot search the web, so add the public pages it should read too. Without one, name public pages in request instead. For a change, leave out to keep them. An empty list removes them."),
            "browser":{"type":"string","enum":["my_chrome","own"],"description":"Where it reads the sites. Leave out unless the person named one: my_chrome for their own Chrome or everyday browser, own for the agent's own browser. They decide it on the card."},
            "apps":list("Connected apps it may read, by name. For a change, leave out to keep them. An empty list removes them."),
            "paused":{"type":"boolean","description":"For a change, leave out to keep it as it is."},
            "use_model":text(MODEL)}},
        "sign_in":list("The sites from routine.sites where the person has to sign in once by hand. Leave out when that is all of them.")}})
}

/// The same with nothing extra allowed, for the check after the call was tidied.
fn strict_schema() -> Value {
    let mut schema = one_schema();
    for part in ["agent", "routine"] {
        schema["properties"][part]["properties"]["model"] = json!({"type":"string"});
    }
    schema["properties"]["routine"]["properties"]["schedule"]["enum"] =
        json!(KINDS.map(|kind| if kind == "after_work_run" { "after_run" } else { kind }));
    for part in ["/properties/agent", "/properties/routine", ""] {
        if let Some(part) = schema.pointer_mut(part) {
            part["additionalProperties"] = json!(false);
        }
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(args: Value) -> String {
        read(args).err().map(|w| w.for_model()).unwrap_or_default()
    }

    #[test]
    fn what_a_model_clearly_meant_is_put_where_it_belongs() {
        let good = |args: Value| json!(read(args).unwrap());
        // Every invented field is null, the agent sits in the routine and the date has its own name.
        let plan = good(json!({"agent":null,"routine":{"agent":"Brief writer","name":"Brief","request":"Read my mail.",
            "request_v2":null,"schedule":"once","date":"2026-12-24","time":"15:00","hours":null,"sites":"mail.example.com, chat.example.com"}}));
        assert_eq!(plan["agent"]["name"], "Brief writer");
        assert_eq!(plan["routine"]["on"], "2026-12-24");
        assert_eq!(plan["routine"]["sites"], json!(["mail.example.com", "chat.example.com"]));
        // A date where the time belongs, and a routine without its own object.
        let plan = good(json!({"name":"Brief","prompt":"Read my mail.","schedule":"once","time":"2026-12-24T07:30:00"}));
        assert_eq!((&plan["routine"]["on"], &plan["routine"]["time"]), (&json!("2026-12-24"), &json!("07:30")));
        assert_eq!(plan["routine"]["request"], "Read my mail.");
        let plan = good(json!({"routine":{"change":"Brief","schedule":"weekly","days":["mon","thu"],"hours":"4"}}));
        assert_eq!((&plan["routine"]["on"], &plan["routine"]["hours"]), (&json!("mon,thu"), &json!(4)));
        let plan = good(json!({"routine":{"change":"Brief","schedule":"monthly","on":[1,15],"time":["9:00","15:00"]}}));
        assert_eq!((&plan["routine"]["on"], &plan["routine"]["time"]), (&json!("1,15"), &json!("9:00,15:00")));
        // A window of hours is a list of times.
        for (schedule, time) in [("every_hours", "09:00-18:00"), ("daily", "9:00 - 18:00"), ("every_hours", "09:00,12:00,15:00,18:00")] {
            let plan = good(json!({"routine":{"change":"Brief","schedule":schedule,"time":time,"hours":3}}));
            assert_eq!(plan["routine"], json!({"change":"Brief","name":"","request":"","schedule":"daily","time":"09:00,12:00,15:00,18:00"}));
        }
    }

    #[test]
    fn a_wrong_field_is_named_with_what_is_wrong_and_an_example() {
        let said = told(json!({"routine":{"name":"Brief","plugins":["x"]}}));
        assert!(said.starts_with("routine.plugins does not exist. routine takes only change, name, request"), "{said}");
        assert!(said.contains(EXAMPLE));
        let said = told(json!({"routine":{"name":"Brief","request":"Read my mail.","schedule":"every morning"}}));
        assert!(said.contains("'routine.schedule'") && said.contains("allowed options") && said.contains("Example: {"), "{said}");
        assert!(told(json!({"agent":{"name":"Brief","full":true}})).contains("agent.full does not exist"));
        assert!(told(json!("brief")).contains("Send one object"));
        // Two things that were forgotten are one answer.
        let mut args = json!({"agent":{"name":"Brief writer","screen":"browser"},"routine":{"name":"Brief","schedule":"daily"}});
        let said = told(args.clone());
        assert!(said.starts_with("routine.request: It is missing.") && said.contains("routine.sites: The agent gets a browser"), "{said}");
        args["routine"]["request"] = json!("Read my chat messages.");
        assert!(told(args.clone()).starts_with("routine.sites: The agent gets a browser"));
        args["sign_in"] = json!(["chat.example.com"]);
        assert_eq!(told(args), "");
        // The example itself works.
        assert_eq!(told({
            let mut example: Value = serde_json::from_str(EXAMPLE).unwrap();
            example.as_object_mut().unwrap().remove("title");
            example
        }), "");
    }
}
