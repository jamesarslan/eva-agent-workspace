//! Several agents in one call. A member is one flat object, because small models get lost in deep
//! ones. The nested form of a single agent works as well.
use super::*;

/// Fields that mean the same in a member.
const SAME: [(&str, &str); 8] = [
    ("job", "role"),
    ("purpose", "role"),
    ("description", "role"),
    ("agent_name", "name"),
    ("use_model", "model"),
    ("prompt", "request"),
    ("task", "request"),
    ("does", "request"),
];

pub(super) fn schema() -> Value {
    json!({"type":"array","minItems":2,"maxItems":5,
        "description":"Two to five agents that work together, all in this one call. Use it instead of agent and routine when more than one agent is wanted. One card shows all of them.",
        "items":{"type":"object","properties":{
            "name":text("Short friendly name. The name of a saved agent changes that one."),
            "role":text("Its job in one line"),
            "instructions":text("How it should work and write"),
            "request":text("What to do on every run. A member with starts_after works on the result that it is given. For a saved agent that keeps its request, send an empty text."),
            "schedule":{"type":"string","enum":KINDS},
            "time":text("HH:MM"),
            "on":text("As in routine"),
            "starts_after":text("Name of the member before it. Each result of that one starts this one."),
            "watch_page":text("As in routine"),
            "watch_folder":text("As in routine"),
            "hours":{"type":"integer","minimum":1,"maximum":168},
            "sites":list("As in routine. Leave out for public pages and web search."),
            "apps":list("As in routine"),
            "use_model":text("As in routine")},
        "required":["name","request"]}})
}

/// The members in these arguments, or `None` for a single agent or routine.
pub(super) fn members(args: &mut Value) -> Result<Option<Vec<Value>>, Wrong> {
    let Some(map) = args.as_object_mut() else { return Ok(None) };
    let mut list = |keys: &[&str]| {
        let key = keys.iter().find(|k| map.get(**k).is_some_and(|v| is_list(v)))?;
        map.remove(*key).map(as_list)
    };
    let team = list(&["team", "agents", "members", "agent"]);
    let routines = list(&["routines", "routine"]);
    let Some(mut team) = team.or_else(|| routines.is_some().then(Vec::new)) else { return Ok(None) };
    // Agents in one list and their routines in another.
    let paired = team.len() == routines.as_ref().map_or(0, Vec::len);
    for (at, mut routine) in routines.into_iter().flatten().enumerate() {
        let owner = routine.as_object_mut().and_then(|r| r.remove("agent"));
        let owner = owner.and_then(|a| a.as_str().or_else(|| a["name"].as_str()).map(str::to_owned));
        let own = |m: &Value| name_of(m).zip(owner.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
        let place = team.iter().position(own).or(paired.then_some(at));
        match place.and_then(|at| team.get_mut(at)?.as_object_mut()).filter(|m| !m.contains_key("routine")) {
            Some(member) => {
                member.insert("routine".into(), routine);
            }
            None => team.push(match owner {
                Some(name) => json!({"agent":{"name":name},"routine":routine}),
                None => json!({"routine":routine}),
            }),
        }
    }
    // One more agent beside the list is a member too.
    if ["agent", "routine"].iter().any(|k| map.contains_key(*k)) {
        let one: Map<String, Value> = ["agent", "routine", "sign_in"].iter().filter_map(|k| map.remove_entry(*k)).collect();
        team.insert(0, Value::Object(one));
    }
    known(map, "", &["title", "team"])?;
    Ok(Some(team))
}

fn is_list(value: &Value) -> bool {
    value.is_array() || value.as_str().is_some_and(|s| s.trim_start().starts_with('['))
}

fn as_list(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::String(text) => serde_json::from_str(&text).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn name_of(member: &Value) -> Option<&str> {
    member["name"].as_str().or_else(|| member["agent"]["name"].as_str()).or_else(|| member["agent"].as_str())
}

pub(super) fn read(members: Vec<Value>) -> Result<Setup, Wrong> {
    if members.is_empty() {
        return Err(Wrong::new("team", "Name the agents of the team.", TEAM));
    }
    let mut team = Vec::new();
    for (at, member) in members.into_iter().enumerate() {
        let name = name_of(&member).map_or_else(|| format!("Member {}", at + 1), str::to_owned);
        let member = one(member).map_err(|w| Wrong { text: format!("{name}: {}", w.for_model()), field: "team", example: "" })?;
        team.push(json!(member));
    }
    if team.len() == 1 {
        return serde_json::from_value(team.remove(0)).map_err(|why| Wrong::new("", format!("{why}."), EXAMPLE));
    }
    serde_json::from_value(json!({"team":team})).map_err(|why| Wrong::new("team", format!("{why}."), TEAM))
}

/// One member as a plan of its own. What is missing in it is told for the whole team later, when
/// it is known which members exist already.
fn one(member: Value) -> Result<Setup, Wrong> {
    let Value::Object(mut flat) = member else {
        return Err(Wrong::new("", "A member is an object with name, role, request and schedule.", TEAM));
    };
    for (other, name) in SAME {
        if let Some(value) = flat.remove(other) {
            flat.entry(name).or_insert(value);
        }
    }
    let mut agent = match flat.remove("agent") {
        Some(Value::String(name)) => json!({"name":name}).as_object().cloned().unwrap_or_default(),
        Some(Value::Object(agent)) => agent,
        _ => Map::new(),
    };
    let mut routine = match flat.remove("routine") {
        Some(Value::Object(routine)) => routine,
        _ => Map::new(),
    };
    let sign_in = flat.remove("sign_in").or_else(|| routine.remove("sign_in"));
    routine.remove("agent");
    for (key, value) in flat {
        let place = if AGENT[..4].contains(&key.as_str()) { &mut agent } else { &mut routine };
        place.entry(key).or_insert(value);
    }
    tidy_routine(&mut routine)?;
    known(&agent, "agent", &AGENT)?;
    known(&routine, "routine", &ROUTINE[..16])?;
    // An agent without work of its own answers in chat with this model.
    let only_model = routine.keys().all(|k| k == "model");
    if let Some(model) = routine.get("model").filter(|_| only_model).cloned() {
        agent.entry("model").or_insert(model);
    }
    let mut plan = Map::new();
    if !agent.is_empty() {
        plan.insert("agent".into(), Value::Object(agent));
    }
    if !only_model {
        plan.insert("routine".into(), Value::Object(routine));
    }
    if let Some(mut sites) = sign_in {
        one_text_as_list(&mut sites);
        plan.insert("sign_in".into(), sites);
    }
    let plan = Value::Object(plan);
    eva_harness::schema::validate(&strict_schema(), &plan).map_err(|why| Wrong::new("", format!("{why}."), ""))?;
    serde_json::from_value(plan).map_err(|why| Wrong::new("", format!("{why}."), ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good(args: Value) -> Value {
        json!(super::super::read(args).map_err(|w| w.for_model()).unwrap())
    }

    #[test]
    fn a_team_is_read_from_every_shape_that_models_use() {
        let mut example: Value = serde_json::from_str(TEAM).unwrap();
        example.as_object_mut().unwrap().remove("title");
        let team = good(example);
        assert_eq!(team["team"][0]["agent"]["name"], "Tender scout");
        assert_eq!(team["team"][0]["routine"]["schedule"], "weekdays");
        assert_eq!(team["team"][1]["routine"]["schedule"], "after_routine");
        assert_eq!(team["team"][1]["routine"]["on"], "Tender scout");

        // Two lists, text instead of a list, the nested form, and one agent beside the list.
        let two = good(json!({"agents":[{"name":"A"},{"name":"B"}],"routines":[
            {"agent":"B","request":"Check it.","schedule":"after_routine","after":"A"},{"agent":"A","request":"Look.","schedule":"daily"}]}));
        assert_eq!(two["team"][1]["routine"]["on"], "A");
        assert_eq!(two["team"][0]["routine"]["request"], "Look.");
        let text = good(json!({"team":"[{\"name\":\"A\",\"task\":\"Look.\",\"schedule\":\"every day\"},{\"name\":\"B\"}]"}));
        assert_eq!(text["team"][0]["routine"]["schedule"], "daily");
        assert!(text["team"][1]["routine"].is_null());
        let nested = good(json!({"agent":{"name":"A"},"routine":{"request":"Look.","schedule":"daily"},
            "team":[{"agent":{"name":"B","role":"Second"},"routine":{"name":"Second look","request":"Check.","after":"A"}}]}));
        assert_eq!((&nested["team"][0]["agent"]["name"], &nested["team"][1]["routine"]["name"]), (&json!("A"), &json!("Second look")));
        // A list with one member is a single agent.
        assert_eq!(good(json!({"team":[{"name":"A","request":"Look.","schedule":"daily"}]}))["agent"]["name"], "A");
        let model = good(json!({"team":[{"name":"A","request":"Look.","schedule":"daily","model":"lane:x:high"},{"name":"B","model":"lane:y"}]}));
        assert_eq!((&model["team"][0]["routine"]["model"], &model["team"][1]["agent"]["model"]), (&json!("lane:x:high"), &json!("lane:y")));
    }

    #[test]
    fn another_routine_is_never_taken_for_a_work_run() {
        let on = |routine: Value| good(json!({"routine":routine}))["routine"].clone();
        let named = on(json!({"name":"B","request":"Check.","schedule":"after_work_run","when":"Tender scout"}));
        assert_eq!((&named["schedule"], &named["on"]), (&json!("after_routine"), &json!("Tender scout")));
        assert!(named["when"].is_null() || named["when"] == "");
        let named = on(json!({"name":"B","request":"Check.","schedule":"after_run","after":"Tender scout","when":"done"}));
        assert_eq!(named["schedule"], "after_routine");
        let work = on(json!({"name":"B","request":"Check.","schedule":"after_work_run","when":"failed"}));
        assert_eq!((&work["schedule"], &work["when"]), (&json!("after_run"), &json!("failed")));
        // What a page and a folder mean.
        let page = on(json!({"name":"B","request":"Tell me.","url":"example.com/tenders"}));
        assert_eq!((&page["schedule"], &page["on"]), (&json!("page_changes"), &json!("example.com/tenders")));
        let timed = on(json!({"name":"B","request":"Tell me what is new.","schedule":"daily","page":"https://example.com"}));
        assert_eq!((&timed["schedule"], &timed["request"]), (&json!("daily"), &json!("Tell me what is new.\nPage: https://example.com")));
        let alone = json!({"routine":{"name":"B","schedule":"daily","page":"https://example.com"}});
        assert_eq!(super::super::read(alone).unwrap_err().field, "routine.request", "a page alone does not say what to do");
        assert!(super::super::read(json!({"routine":{"name":"B","request":"x","schedule":"daily","folder":"~/inbox"}})).is_err());
    }

    /// A local model writes the fields of an inner object in one order only: the required ones and
    /// then the others from A to Z. An example in another order would lead it to leave some out.
    #[test]
    fn the_examples_can_be_copied_by_a_model_that_writes_fields_in_one_order() {
        let offered = super::super::schema();
        let check = |example: &str, part: &str, schema: &Value| {
            let required = schema["required"].as_array().cloned().unwrap_or_default();
            let fields: Value = serde_json::from_str(part).unwrap();
            // A map gives its keys from A to Z.
            let keys: Vec<&String> = fields.as_object().unwrap().keys().collect();
            assert!(keys.iter().all(|k| schema["properties"][k.as_str()].is_object()), "{part}");
            let (mut order, rest): (Vec<_>, Vec<_>) = keys.into_iter().partition(|k| required.contains(&json!(k)));
            order.extend(rest);
            let at: Vec<_> = order.iter().map(|k| part.find(&format!("\"{k}\":")).unwrap()).collect();
            assert!(at.is_sorted(), "{example}: {order:?}");
        };
        let items = &offered["properties"]["team"]["items"];
        let members = TEAM.split_once('[').unwrap().1.trim_end_matches("]}");
        for member in members.split_inclusive('}') {
            check(TEAM, member.trim_start_matches(','), items);
        }
        let routine = EXAMPLE.split_once("\"routine\":").unwrap().1.split_once('}').unwrap().0;
        check(EXAMPLE, &format!("{routine}}}"), &offered["properties"]["routine"]);
    }
}
