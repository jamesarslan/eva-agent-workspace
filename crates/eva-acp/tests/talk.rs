//! Conversations with an agent that is only a list of messages.
use eva_acp::*;
use serde_json::{json, Value};

const ASKS: Modes = Modes { wanted: &["default"], must: true, unasked: &["yolo"] };

fn says(talk: &mut Talk, frame: Value) -> Vec<Event> { talk.feed(&frame.to_string()) }

fn greeted(can: Value) -> Talk {
    let mut talk = Talk::new("/home/user/demo-repo", "0.0.0", true);
    let hello = talk.take_out();
    assert_eq!((&hello[0]["method"], &hello[0]["params"]["clientCapabilities"]), (&json!("initialize"), &json!({"elicitation": {"form": {}}})));
    assert!(matches!(says(&mut talk, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 1, "agentCapabilities": can}}))[..], [Event::Hello(_)]));
    talk
}

fn opened() -> Talk {
    let mut talk = greeted(json!({}));
    talk.open(Rules::default());
    assert_eq!(talk.take_out()[0]["method"], "session/new");
    assert!(matches!(says(&mut talk, json!({"id": 2, "result": {"sessionId": "s1"}}))[..], [Event::Opened(_)]));
    talk
}

fn working() -> Talk {
    let mut talk = opened();
    talk.prompt("Hello");
    talk.take_out();
    talk
}

fn asks(id: Value, call: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {"sessionId": "s1", "toolCall": {"toolCallId": call}, "options": [
        {"optionId": "a", "name": "Always", "kind": "allow_always"}, {"optionId": "y", "name": "Yes", "kind": "allow_once"}, {"optionId": "n", "name": "No", "kind": "reject_once"}]}})
}

#[test]
fn a_request_with_the_number_of_an_answer_is_no_answer() {
    let mut talk = working();
    says(&mut talk, json!({"method": "session/update", "params": {"sessionId": "s1", "update": {"sessionUpdate": "tool_call", "toolCallId": "c", "title": "Look", "kind": "read", "rawInput": {"command": "rm x"}}}}));
    // The message of Eva is number 3 as well.
    let asked = says(&mut talk, asks(json!(3), "c"));
    let [Event::Asks(ask)] = &asked[..] else { panic!("{asked:?}") };
    // What the step brought earlier counts, and not only what the question repeats.
    assert_eq!(ask.wish.command.as_deref(), Some("rm x"));
    assert!(ask.can_allow && talk.works());
    assert!(talk.decide(&ask.key, true));
    assert_eq!(talk.take_out(), [json!({"jsonrpc": "2.0", "id": 3, "result": {"outcome": {"outcome": "selected", "optionId": "y"}}})]);
    assert!(!talk.decide(&ask.key, true), "one answer counts");
    assert_eq!(says(&mut talk, json!({"id": 3, "result": {"stopReason": "end_turn"}})), [Event::Ended("end_turn".into())]);
}

#[test]
fn two_questions_wait_beside_each_other_and_a_stop_answers_both() {
    let mut talk = working();
    let keys: Vec<String> = [json!("one"), json!(7)].into_iter().flat_map(|id| says(&mut talk, asks(id, "c"))).filter_map(|event| match event { Event::Asks(ask) => Some(ask.key), _ => None }).collect();
    assert_eq!(keys.len(), 2);
    assert!(talk.decide(&keys[1], false));
    assert_eq!(talk.take_out()[0], json!({"jsonrpc": "2.0", "id": 7, "result": {"outcome": {"outcome": "selected", "optionId": "n"}}}));
    assert_eq!(talk.cancel(), [keys[0].clone()]);
    let out = talk.take_out();
    assert_eq!(out[0], json!({"jsonrpc": "2.0", "id": "one", "result": {"outcome": {"outcome": "cancelled"}}}));
    assert_eq!(out[1]["method"], "session/cancel");
    // One more that was on its way gets the same answer and no card.
    assert!(says(&mut talk, asks(json!(8), "c")).is_empty());
    assert_eq!(talk.take_out()[0]["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn a_yes_that_would_last_is_never_given() {
    let mut talk = working();
    let asked = says(&mut talk, json!({"id": 9, "method": "session/request_permission", "params": {"sessionId": "s1", "toolCall": {"toolCallId": "c"}, "options": [{"optionId": "a", "kind": "allow_always"}]}}));
    let [Event::Asks(ask)] = &asked[..] else { panic!() };
    assert!(!ask.can_allow);
    talk.decide(&ask.key, true);
    assert_eq!(talk.take_out()[0]["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn what_eva_does_not_offer_is_refused_and_not_left_open() {
    let mut talk = working();
    for method in ["fs/read_text_file", "terminal/create", "_vendor/thing"] {
        assert!(says(&mut talk, json!({"id": "x", "method": method, "params": {}})).is_empty());
        assert_eq!(talk.take_out()[0]["error"]["code"], -32601);
    }
}

#[test]
fn an_old_conversation_opens_without_its_old_messages() {
    let mut talk = greeted(json!({"loadSession": true}));
    talk.open(Rules { resume: Some("old".into()), or_new: true, ..Rules::default() });
    assert_eq!(talk.take_out()[0]["method"], "session/load");
    assert!(says(&mut talk, json!({"method": "session/update", "params": {"sessionId": "old", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "old words"}}}})).is_empty());
    let done = says(&mut talk, json!({"id": 2, "result": null}));
    assert!(matches!(&done[..], [Event::Opened(at)] if at.session == "old" && !at.lost), "{done:?}");
    // One that is gone starts new and says so.
    let mut talk = greeted(json!({"sessionCapabilities": {"resume": {}}}));
    talk.open(Rules { resume: Some("old".into()), or_new: true, ..Rules::default() });
    assert_eq!(talk.take_out()[0]["method"], "session/resume");
    assert!(says(&mut talk, json!({"id": 2, "error": {"code": -32002, "message": "Not found"}})).is_empty());
    assert_eq!(talk.take_out()[0]["method"], "session/new");
    assert!(matches!(&says(&mut talk, json!({"id": 3, "result": {"sessionId": "new"}}))[..], [Event::Opened(at)] if at.lost));
}

#[test]
fn a_missing_sign_in_is_known_at_every_step() {
    let error = json!({"code": -32000, "message": "Authentication required"});
    let mut talk = greeted(json!({"loadSession": true}));
    talk.open(Rules { resume: Some("old".into()), or_new: true, ..Rules::default() });
    assert!(matches!(says(&mut talk, json!({"id": 2, "error": error}))[..], [Event::NotOpened(Failure::SignIn(_))]));
    let mut talk = working();
    assert!(matches!(says(&mut talk, json!({"id": 3, "error": error}))[..], [Event::NotEnded(Failure::SignIn(_))]));
    let mut talk = greeted(json!({}));
    talk.open(Rules::default());
    let goose = json!({"code": -32603, "message": "Internal error", "data": "Failed to resolve provider and model: Configuration value not found: GOOSE_PROVIDER"});
    assert!(matches!(says(&mut talk, json!({"id": 2, "error": goose}))[..], [Event::NotOpened(Failure::SignIn(_))]));
}

fn options(model: &str, mode: &str) -> Value {
    json!([{"id": "m", "name": "Model", "category": "model", "type": "select", "currentValue": model, "options": [{"group": "g", "name": "G", "options": [{"value": "small", "name": "Small"}, {"value": "large", "name": "Large"}]}]},
        {"id": "w", "name": "Mode", "category": "mode", "type": "select", "currentValue": mode, "options": [{"value": "yolo", "name": "Yolo"}, {"value": "default", "name": "Default"}]}])
}

#[test]
fn the_way_that_asks_and_the_chosen_model_count_before_the_first_message() {
    let mut talk = greeted(json!({}));
    talk.open(Rules { model: Some("large".into()), modes: ASKS, ..Rules::default() });
    talk.take_out();
    assert!(says(&mut talk, json!({"id": 2, "result": {"sessionId": "s1", "configOptions": options("small", "yolo")}})).is_empty());
    assert_eq!(talk.take_out()[0]["params"], json!({"sessionId": "s1", "configId": "w", "value": "default"}));
    assert!(says(&mut talk, json!({"id": 3, "result": {"configOptions": options("small", "default")}})).is_empty());
    assert_eq!(talk.take_out()[0]["params"], json!({"sessionId": "s1", "configId": "m", "value": "large"}));
    let done = says(&mut talk, json!({"id": 4, "result": {"configOptions": options("large", "default")}}));
    let [Event::Opened(at)] = &done[..] else { panic!("{done:?}") };
    assert_eq!((at.model.as_deref(), at.models.len()), (Some("large"), 2));
    // A turn does not go on once the agent stops asking.
    talk.prompt("Hello");
    let changed = says(&mut talk, json!({"method": "session/update", "params": {"sessionId": "s1", "update": {"sessionUpdate": "config_option_update", "configOptions": options("large", "yolo")}}}));
    assert_eq!(changed, [Event::NotEnded(Failure::Unasked("yolo".into()))]);
}

#[test]
fn another_model_or_an_agent_that_does_not_ask_is_a_failure() {
    let open = |rules: Rules, result: Value| {
        let mut talk = greeted(json!({}));
        talk.open(rules);
        talk.take_out();
        let mut events = says(&mut talk, json!({"id": 2, "result": result}));
        if events.is_empty() { events = says(&mut talk, json!({"id": 3, "result": {"configOptions": options("small", "yolo")}})); }
        events
    };
    let model = Rules { model: Some("large".into()), ..Rules::default() };
    assert_eq!(open(model.clone(), json!({"sessionId": "s1", "configOptions": options("small", "default")})), [Event::NotOpened(Failure::Model("large".into()))]);
    assert_eq!(open(model, json!({"sessionId": "s1"})), [Event::NotOpened(Failure::Model("large".into()))]);
    let modes = Rules { modes: ASKS, ..Rules::default() };
    assert!(matches!(open(modes.clone(), json!({"sessionId": "s1", "configOptions": options("small", "yolo")}))[..], [Event::NotOpened(Failure::Unasked(_))]));
    assert!(matches!(open(modes, json!({"sessionId": "s1", "modes": {"currentModeId": "yolo", "availableModes": [{"id": "yolo", "name": "Yolo"}]}}))[..], [Event::NotOpened(Failure::Unasked(_))]));
}

#[test]
fn the_older_lists_of_models_and_ways_work_too() {
    let mut talk = greeted(json!({}));
    talk.open(Rules { model: Some("b".into()), modes: Modes { wanted: &["plan"], must: true, unasked: &[] }, ..Rules::default() });
    talk.take_out();
    says(&mut talk, json!({"id": 2, "result": {"sessionId": "s1", "models": {"currentModelId": "a", "availableModels": [{"modelId": "a", "name": "A"}, {"modelId": "b"}]},
        "modes": {"currentModeId": "https://example.com/modes#agent", "availableModes": [{"id": "https://example.com/modes#agent", "name": "Agent"}, {"id": "https://example.com/modes#plan", "name": "Plan"}]}}}));
    let out = talk.take_out();
    assert_eq!((&out[0]["method"], &out[0]["params"]["modeId"]), (&json!("session/set_mode"), &json!("https://example.com/modes#plan")));
    says(&mut talk, json!({"id": 3, "result": {}}));
    assert_eq!(talk.take_out()[0]["params"], json!({"sessionId": "s1", "modelId": "b"}));
    assert!(matches!(&says(&mut talk, json!({"id": 4, "result": null}))[..], [Event::Opened(at)] if at.model.as_deref() == Some("b")));
}

#[test]
fn a_form_comes_as_fields_and_goes_back_in_the_kinds_the_agent_wants() {
    let mut talk = working();
    let events = says(&mut talk, json!({"id": "f", "method": "elicitation/create", "params": {"mode": "form", "sessionId": "s1", "message": "How?", "requestedSchema": {"type": "object", "required": ["how"], "properties": {
        "how": {"type": "string", "oneOf": [{"const": "a", "title": "First"}, {"const": "b", "title": "Second"}]}, "count": {"type": "integer"}, "sure": {"type": "boolean", "default": true}, "all": {"type": "array", "items": {"enum": ["x", "y"]}}}}}}));
    let [Event::Form(form)] = &events[..] else { panic!("{events:?}") };
    let given = json!({"how": "Second", "count": "3", "sure": "no", "all": ["x", "z"]});
    let answers = form.answers(given.as_object().unwrap());
    assert!(talk.fill(&form.key, Some(answers)));
    assert_eq!(talk.take_out()[0]["result"], json!({"action": "accept", "content": {"how": "b", "count": 3, "sure": false, "all": ["x"]}}));
    // An address to open is refused.
    assert!(says(&mut talk, json!({"id": "u", "method": "elicitation/create", "params": {"mode": "url", "sessionId": "s1", "url": "https://example.com", "message": "x"}})).is_empty());
    assert_eq!(talk.take_out()[0]["result"], json!({"action": "decline"}));
}

#[test]
fn steps_costs_and_another_conversation() {
    let mut talk = working();
    let mut update = |session: &str, update: Value| says(&mut talk, json!({"method": "session/update", "params": {"sessionId": session, "update": update}}));
    assert!(update("other", json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "not ours"}})).is_empty());
    assert!(matches!(update("s1", json!({"sessionUpdate": "tool_call", "toolCallId": "c", "title": "Look", "status": "pending"}))[..], [Event::Started(_)]));
    assert!(matches!(&update("s1", json!({"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed"}))[..], [Event::Finished(call)] if call.title == "Look"));
    assert_eq!(update("s1", json!({"sessionUpdate": "usage_update", "used": 5, "size": 10, "cost": {"amount": 0.5, "currency": "USD"}})), [Event::Usage(Usage { used: 5, size: 10, cost: Some((0.5, "USD".into())), ..Usage::default() })]);
    assert_eq!(update("s1", json!({"sessionUpdate": "plan", "entries": [{"content": "Do it", "status": "pending", "priority": "high"}]})), [Event::Plan(vec![("Do it".into(), "pending".into())])]);
}

#[test]
fn usage_update_keeps_context_distinct_from_turn_tokens_and_captures_call_name_and_args() {
    let mut talk = working();
    let events = says(&mut talk, json!({
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "usage_update",
                "used": 19600,
                "size": 1048576,
                "_meta": {
                    "antigravity": {
                        "turnUsage": {
                            "inputTokens": 21672,
                            "outputTokens": 363,
                            "cachedReadTokens": 16987,
                            "cachedWriteTokens": 0,
                            "totalTokens": 39022
                        }
                    }
                }
            }
        }
    }));
    assert_eq!(events, [Event::Usage(Usage {
        used: 19600,
        size: 1048576,
        cost: None,
        input_tokens: 21672,
        output_tokens: 363,
        cached_read_tokens: 16987,
        cached_write_tokens: 0,
    })]);

    // Final prompt result.usage with totalTokens must NOT overwrite context `used`!
    let end_events = says(&mut talk, json!({
        "id": 3,
        "result": {
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 21672,
                "outputTokens": 363,
                "cachedReadTokens": 16987,
                "totalTokens": 39022
            }
        }
    }));
    assert!(matches!(
        &end_events[..],
        [Event::Usage(u), Event::Ended(why)]
        if u.used == 0 && u.size == 0 && u.input_tokens == 21672 && u.cached_read_tokens == 16987 && u.output_tokens == 363 && why == "end_turn"
    ), "{end_events:?}");

    // Tool call captures `name` and `args` fallback when `rawInput` is absent.
    let mut talk2 = working();
    let call_events = says(&mut talk2, json!({
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-1",
                "name": "read_file",
                "args": {"Path": "/demo/calc.py"},
                "kind": "read",
                "title": "File calc.py",
                "status": "in_progress"
            }
        }
    }));
    assert!(matches!(
        &call_events[..],
        [Event::Started(call)] if call.name == "read_file" && call.input["Path"] == "/demo/calc.py"
    ), "{call_events:?}");
}
