use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;

struct Fake {
    responses: RefCell<VecDeque<Value>>,
    writes: RefCell<Vec<Value>>,
}
impl Fake {
    fn new(replies: Vec<Value>) -> Self {
        Self {
            responses: RefCell::new(replies.into()),
            writes: RefCell::new(Vec::new()),
        }
    }
}
impl Receiver for Fake {
    fn request(&self, body: Option<&Value>) -> Result<Report> {
        if let Some(b) = body {
            self.writes.borrow_mut().push(b.clone())
        }
        let reply = self
            .responses
            .borrow_mut()
            .pop_front()
            .expect("unexpected request");
        Ok(serde_json::from_value(reply).unwrap())
    }
}
#[derive(Default)]
struct User {
    input: VecDeque<(bool, String)>,
    lines: Vec<String>,
}
impl Dialog for User {
    fn ask(&mut self, _: &str, secret: bool) -> Result<String> {
        let (hide, s) = self.input.pop_front().expect("unexpected prompt");
        assert_eq!(secret, hide);
        Ok(s)
    }
    fn note(&mut self, line: &str) -> Result<()> {
        self.lines.push(line.into());
        Ok(())
    }
}
impl User {
    fn with(inputs: &[(bool, &str)]) -> Self {
        Self {
            input: inputs
                .iter()
                .map(|(hide, s)| (*hide, s.to_string()))
                .collect(),
            ..Self::default()
        }
    }
}
const ID: &str = "0123456789abcdef0123456789abcdef";
fn current(state: &str) -> Value {
    json!({"can_connect":true,"accounts":[{"id":ID,"kind":"telegram","state":state,"label":"Tablet",
      "pair_url":"https://t.me/ExampleBot?start=one-time","bot_name":"ExampleBot","peer_hint":"9273"}],
      "projects":[{"id":"demo","name":"Demo"}]})
}
fn none() -> Value {
    json!({"can_connect":true,"accounts":[]})
}

#[test]
fn matching_prefixes_show_unique_ids_and_never_choose_the_first_account() {
    let mut value = current("ready");
    let mut second = value["accounts"][0].clone();
    second["id"] = json!("01234567aabcdef0123456789abcdef0");
    value["accounts"].as_array_mut().unwrap().push(second);
    let report: Report = serde_json::from_value(value).unwrap();
    assert!(report.find("01234567").is_err());
    for as_json in [false, true] {
        let output = report.summary(as_json);
        for id in ["012345678", "01234567a"] {
            assert!(output.contains(id));
            assert!(report.find(id).unwrap().id.starts_with(id));
        }
    }
}

#[test]
fn no_pairing_or_identity_in_script_output_and_no_inputs_outside_owner_terminal() {
    for as_json in [true, false] {
        let api = Fake::new(vec![current("pairing")]);
        let text = execute(&api, &mut User::default(), Action::Status, false, as_json)
            .unwrap()
            .unwrap();
        assert!(text.contains("01234567") && text.contains("pairing"));
        for value in [ID, "9273", "ExampleBot", "one-time", "https://"] {
            assert!(!text.contains(value));
        }
    }
    for (interactive, as_json) in [(true, true), (false, true), (false, false)] {
        let api = Fake::new(vec![]);
        assert_eq!(
            execute(
                &api,
                &mut User::default(),
                Action::Telegram,
                interactive,
                as_json
            ),
            Err(NO_TERMINAL)
        );
    }
    let api = Fake::new(vec![json!({"can_connect":false,"accounts":[]})]);
    assert_eq!(
        execute(&api, &mut User::default(), Action::Whatsapp, true, false),
        Err(OWNER)
    );
    assert!(api.writes.borrow().is_empty());
}

#[test]
fn private_telegram_setup_requires_confirmation_and_only_displays_the_intended_link() {
    let key = format!("1234:{}", "x".repeat(26));
    for accept in [false, true] {
        let api = Fake::new(vec![none(), current("pairing")]);
        let mut user = User::with(&[
            (false, "Tablet"),
            (true, &key),
            (false, if accept { "yes" } else { "no" }),
        ]);
        assert_eq!(
            execute(&api, &mut user, Action::Telegram, true, false).is_ok(),
            accept
        );
        let text = user.lines.join(" ");
        assert!(!text.contains(&key));
        assert_eq!(
            text.contains("https://t.me/ExampleBot?start=one-time"),
            accept
        );
        let calls = api.writes.borrow();
        assert_eq!(calls.len(), usize::from(accept));
        if accept {
            assert_eq!(calls[0]["token"], key);
            assert_eq!(calls[0]["project_ids"], json!([]));
        }
    }
    for bad in [
        "https://example.com/ExampleBot?start=one",
        "https://t.me/OtherBot?start=bad",
        "https://t.me/ExampleBot?start=bad#url",
        "https://t.me/ExampleBot?start=bad\n",
    ] {
        let mut r = current("pairing");
        r["accounts"][0]["pair_url"] = json!(bad);
        let api = Fake::new(vec![r]);
        let mut user = User::default();
        assert!(execute(&api, &mut user, Action::Pair { id: ID.into() }, true, false).is_err());
        assert!(!user.lines.join(" ").contains("https://"));
    }
}

#[test]
fn one_sender_must_match_what_the_receiver_just_saw() {
    for id in ["9273", "9274", ""] {
        let api = Fake::new(vec![current("confirm"), current("ready")]);
        let mut user = User::with(&[(false, id)]);
        assert_eq!(
            execute(
                &api,
                &mut user,
                Action::Pair { id: ID[..8].into() },
                true,
                false
            )
            .is_ok(),
            id == "9273"
        );
        let bodies = api.writes.borrow();
        if id == "9273" {
            assert_eq!(
                bodies[0],
                json!({"action":"approve","id":ID,"peer_hint":id})
            );
        } else {
            assert!(bodies.is_empty())
        }
    }
    let mut dup = current("confirm");
    let mut other = dup["accounts"][0].clone();
    other["id"] = json!("01234567888888888888888888888888");
    dup["accounts"].as_array_mut().unwrap().push(other);
    let r: Report = serde_json::from_value(dup).unwrap();
    assert!(r.find("01234567").is_err());
    assert!(r.find(ID).is_ok());
}

#[test]
fn link_existing_bot_without_creating_a_second_receiver_or_requesting_credentials() {
    let existing = json!({"can_connect":true,"accounts":[],"legacy_telegram":true,
       "existing_telegram":{"bot_id":"916","peer_hint":"348"}});
    let mut linked = current("ready");
    linked["accounts"][0]["existing"] = json!(true);
    let api = Fake::new(vec![existing, linked]);
    let mut user = User::with(&[(false, "yes")]);
    execute(&api, &mut user, Action::Telegram, true, false).unwrap();
    assert_eq!(
        api.writes.borrow()[0],
        json!({"action":"existing","expected_bot":"916","expected_peer":"348","project_ids":[],"confirm":true})
    );
    assert!(user.lines.join(" ").contains("/chat /agents"));
}

#[test]
fn whatsapp_only_prompts_for_keys_in_private_and_shows_the_local_callback() {
    let callback = format!("http://127.0.0.1:4312/webhooks/whatsapp/{ID}");
    let configured = json!({"can_connect":true,"accounts":[{"id":ID,"state":"checking","kind":"whatsapp","label":"Tablet","webhook_url":callback}]});
    let api = Fake::new(vec![none(), configured]);
    let verify = "v".repeat(28);
    let token = "f".repeat(30);
    let secret = "d".repeat(30);
    let mut user = User::with(&[
        (false, "Tablet"),
        (false, "313"),
        (false, "+87164235"),
        (true, &token),
        (true, &secret),
        (true, &verify),
        (false, "yes"),
    ]);
    execute(&api, &mut user, Action::Whatsapp, true, false).unwrap();
    let text = user.lines.join(" ");
    assert!(text.contains(&callback));
    for sensitive in [token, secret, verify, "87164235".into()] {
        assert!(!text.contains(&sensitive));
    }
    let body = &api.writes.borrow()[0];
    assert_eq!(body["kind"], "whatsapp");
    assert_eq!(body["owner_number"], "87164235");
    assert_eq!(body["project_ids"], json!([]));
}

#[test]
fn a_project_change_pins_the_old_access_and_a_disconnect_needs_consent() {
    let mut end = current("ready");
    end["accounts"][0]["project_ids"] = json!(["demo"]);
    end["accounts"][0]["show_progress"] = json!(true);
    let api = Fake::new(vec![
        current("ready"),
        end.clone(),
        end.clone(),
        end,
        none(),
    ]);
    let mut user = User::with(&[
        (false, "1 1"),
        (false, "yes"),
        (false, "yes"),
        (false, ""),
        (false, "yes"),
    ]);
    execute(
        &api,
        &mut user,
        Action::Projects { id: ID.into() },
        true,
        false,
    )
    .unwrap();
    assert_eq!(
        api.writes.borrow()[0],
        json!({"action":"projects","id":ID,"expected_project_ids":[],"expected_show_progress":false,"project_ids":["demo"],"show_progress":true})
    );
    assert!(execute(
        &api,
        &mut user,
        Action::Disconnect { id: ID.into() },
        true,
        false
    )
    .is_err());
    assert_eq!(api.writes.borrow().len(), 1);
    execute(
        &api,
        &mut user,
        Action::Disconnect { id: ID.into() },
        true,
        false,
    )
    .unwrap();
    assert_eq!(
        api.writes.borrow()[1],
        json!({"action":"disconnect","id":ID})
    );
}

#[test]
fn linked_phone_edits_use_current_revision_and_hide_numbers() {
    let mut old = none();
    old["device"] =
        json!({"state":"paired","id":ID,"contacts":[{"name":"Home","number":"15550120000"}]});
    let report: Report = serde_json::from_value(old.clone()).unwrap();
    assert!(!report.summary(true).contains("15550120000"));
    let mut saved = old.clone();
    saved["device"]["contacts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Other","number":"15550120001"}));
    let api = Fake::new(vec![old, saved]);
    let mut user = User::with(&[
        (false, "add"),
        (false, "Other"),
        (true, "+15550120001"),
        (false, "yes"),
    ]);
    execute(&api, &mut user, Action::Senders, true, false).unwrap();
    let writes = api.writes.borrow();
    assert_eq!(writes[0]["id"], ID);
    assert_eq!(writes[0]["contacts"].as_array().unwrap().len(), 2);
    assert!(!user.lines.join(" ").contains("1555012"));
}
