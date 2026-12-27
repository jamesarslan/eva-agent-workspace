//! Pictures that a tool shows the model.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use eva_harness::{
    ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessError, HarnessEvent, ImageRef, Message, Model,
    ModelReply, Session, Tool, ToolCall, ToolContext, ToolSpec, Workspace,
};
use eva_harness::tools::ReadFileTool;

struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let place = Self(std::env::temp_dir().join(format!("eva-shown-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
        std::fs::create_dir_all(place.0.join("project")).unwrap();
        std::fs::write(place.0.join("project/door.png"), b"\x89PNG\r\n\x1a\nblue").unwrap();
        place
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Opens the picture a number of times and then answers.
struct Looks {
    /// What it says to a picture that it does not take, and with which status.
    refuses: Option<(u16, &'static str)>,
    times: usize,
    asked: Mutex<Vec<Vec<Message>>>,
}

impl Model for Looks {
    fn complete(&self, messages: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let mut asked = self.asked.lock().unwrap();
        asked.push(messages.to_vec());
        if let Some((status, body)) = self.refuses.filter(|_| messages.iter().any(|m| !m.images().is_empty())) {
            return Err(HarnessError::ModelHttp { status, body: body.into() });
        }
        let done = messages.iter().filter(|m| matches!(m, Message::Tool { .. })).count();
        let call = ToolCall { id: format!("c{done}"), name: "read_file".into(), arguments: r#"{"path":"door.png"}"#.into(), provider_data: None };
        Ok(ModelReply {
            content: if done < self.times { String::new() } else { "It is blue.".into() },
            reasoning: None,
            tool_calls: if done < self.times { vec![call] } else { Vec::new() },
            finish_reason: FinishReason::Stop,
            usage: None,
            provider_data: None,
        })
    }
}

const BLIND: Option<(u16, &str)> = Some((500, "image input is not supported - hint: you may need to provide the mmproj"));

fn run(place: &Place, model: &Looks) -> (Session, String, Vec<HarnessEvent>) {
    let harness = Harness::new(Workspace::new(place.0.join("project")).unwrap(), HarnessConfig::default());
    let mut session = Session::create(place.0.join("sessions"), "look").unwrap();
    let mut events = Vec::new();
    let done = harness
        .run_turn(model, &mut session, "What colour is the door?", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |event| events.push(event.clone()))
        .unwrap();
    (session, done.answer, events)
}

#[test]
fn a_picture_that_was_read_stays_with_the_conversation() {
    let place = Place::new();
    let model = Looks { refuses: None, times: 3, asked: Mutex::default() };
    let (session, answer, _) = run(&place, &model);
    assert_eq!(answer, "It is blue.");
    let asked = model.asked.lock().unwrap();
    let last = asked.last().unwrap();
    let shown: Vec<_> = last.iter().flat_map(Message::images).collect();
    assert_eq!(shown.len(), 2, "the third look at the same file says that the model has it");
    assert_eq!((shown[0].name.as_str(), shown[0].mime.as_str()), ("door.png", "image/png"));

    // The file can change or go away. The conversation keeps what the model saw.
    std::fs::remove_file(place.0.join("project/door.png")).unwrap();
    assert_eq!(std::fs::read(&shown[0].path).unwrap(), b"\x89PNG\r\n\x1a\nblue");
    let again = Session::load_file(session.path()).unwrap();
    assert_eq!(again.messages(), session.messages());
    assert!(shown[0].path.starts_with(session.path().with_extension("outputs")), "in the folder that goes away with the session");
}

#[test]
fn a_model_that_cannot_see_goes_on_and_the_person_is_told() {
    let place = Place::new();
    let model = Looks { refuses: BLIND, times: 1, asked: Mutex::default() };
    let (_, answer, events) = run(&place, &model);
    assert_eq!(answer, "It is blue.");
    assert_eq!(model.asked.lock().unwrap().len(), 3, "one request more, without the picture");
    let told = events.iter().filter(|e| matches!(e, HarnessEvent::Warning { message } if message.contains("cannot see pictures"))).count();
    assert_eq!(told, 1);
    let asked = model.asked.lock().unwrap();
    assert!(asked[2].iter().any(|m| matches!(m, Message::Tool { content, .. } if content.contains("this model cannot see pictures"))));
}

#[test]
fn a_damaged_picture_is_left_out_and_the_model_is_not_called_blind() {
    let place = Place::new();
    let model = Looks { refuses: Some((400, "Unable to process input image. Please retry")), times: 1, asked: Mutex::default() };
    let (_, answer, events) = run(&place, &model);
    assert_eq!(answer, "It is blue.");
    let told: Vec<&String> = events.iter().filter_map(|e| if let HarnessEvent::Warning { message } = e { Some(message) } else { None }).collect();
    assert!(matches!(told[..], [one] if one.contains("could not open a picture")), "{told:?}");
    let asked = model.asked.lock().unwrap();
    assert!(asked[2].iter().any(|m| matches!(m, Message::Tool { content, .. } if content.contains("could not be opened"))));
}

#[test]
fn a_document_without_text_says_so_and_a_pipe_is_not_waited_for() {
    let place = Place::new();
    std::fs::write(place.0.join("project/empty.ipynb"), r#"{"nbformat": 4, "cells": []}"#).unwrap();
    let (workspace, cancel) = (Workspace::new(place.0.join("project")).unwrap(), AtomicBool::new(false));
    let read = |path: &str| ReadFileTool.run(serde_json::json!({ "path": path }), &ToolContext::new(&workspace, &cancel));
    let said = read("empty.ipynb");
    assert_eq!((said.content.as_str(), said.is_error), ("[eva: this notebook holds no text.]\n", false));
    #[cfg(unix)]
    {
        assert!(std::process::Command::new("mkfifo").arg(place.0.join("project/pipe")).status().unwrap().success());
        let said = read("pipe");
        assert!(said.is_error && said.content.contains("not an ordinary file"), "{}", said.content);
    }
}

#[test]
fn a_blind_model_goes_on_without_older_pictures_and_never_without_the_new_one() {
    let place = Place::new();
    let harness = Harness::new(Workspace::new(place.0.join("project")).unwrap(), HarnessConfig::default());
    let mut session = Session::create(place.0.join("sessions"), "blind").unwrap();
    let image = |name: &str| {
        let path = place.0.join(name);
        std::fs::write(&path, name).unwrap();
        vec![ImageRef { path, mime: "image/png".into(), name: name.into(), ..Default::default() }]
    };
    let mut ask = |model: &Looks, message| {
        harness.run_message(model, &mut session, message, &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).map(|done| done.answer)
    };
    let looks = |refuses| Looks { refuses, times: 0, asked: Mutex::default() };
    ask(&looks(None), Message::user_with_images("Look", image("old.png"))).unwrap();
    let blind = looks(BLIND);
    assert_eq!(ask(&blind, Message::user("And now?")).unwrap(), "It is blue.");
    let last = blind.asked.lock().unwrap().last().unwrap().clone();
    assert!(last.iter().any(|m| *m == Message::user("Look\n[Image old.png: this model cannot see it]")), "{last:?}");
    let blind = looks(BLIND);
    let refused = ask(&blind, Message::user_with_images("Look", image("new.png"))).unwrap_err();
    assert!(eva_harness::refused_images(&refused), "{refused}");
    assert_eq!(blind.asked.lock().unwrap().len(), 2, "without the older one, and not a third time");
}

const WHOLE: &[u8] = b"\x89PNG\r\n\x1a\nall of it\0\0\0\0IEND\xae\x42\x60\x82";
/// Google's words for a picture or a PDF that it cannot open.
const GOOGLE: &str = "The provided file is malformed or corrupted and could not be decoded.";

/// Refuses every request with a picture that holds the word "damaged", and says no more than that.
/// Opens the files of `opens` one after the other.
struct Opens {
    opens: Vec<&'static str>,
    asked: Mutex<Vec<Vec<Message>>>,
}

impl Opens {
    fn new(opens: &[&'static str]) -> Self {
        Self { opens: opens.to_vec(), asked: Mutex::default() }
    }

    /// The names of the pictures in each request.
    fn got(&self) -> Vec<Vec<String>> {
        self.asked.lock().unwrap().iter().map(|request| request.iter().flat_map(Message::images).map(|image| image.name.clone()).collect()).collect()
    }
}

impl Model for Opens {
    fn complete(&self, messages: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        self.asked.lock().unwrap().push(messages.to_vec());
        let damaged = |image: &ImageRef| std::fs::read(&image.path).unwrap().windows(7).any(|part| part == b"damaged");
        if messages.iter().flat_map(Message::images).any(damaged) {
            return Err(HarnessError::ModelHttp { status: 400, body: GOOGLE.into() });
        }
        let last = messages.iter().rposition(|m| matches!(m, Message::User { .. })).unwrap();
        let done = messages[last..].iter().filter(|m| matches!(m, Message::Tool { .. })).count();
        let call = self.opens.get(done).map(|path| ToolCall {
            id: format!("c{}-{done}", messages.len()), name: "read_file".into(), arguments: format!(r#"{{"path":"{path}"}}"#), provider_data: None,
        });
        Ok(ModelReply {
            content: if call.is_some() { String::new() } else { "Seen.".into() },
            reasoning: None,
            tool_calls: call.into_iter().collect(),
            finish_reason: FinishReason::Stop,
            usage: None,
            provider_data: None,
        })
    }
}

fn ask(place: &Place, session: &mut Session, model: &Opens, message: Message) -> (Result<String, HarnessError>, Vec<String>) {
    let context_budget = eva_harness::ContextBudget { window_tokens: 400_000, ..Default::default() };
    let config = HarnessConfig { max_steps: 60, context_budget, ..Default::default() };
    let harness = Harness::new(Workspace::new(place.0.join("project")).unwrap(), config).with_max_tool_calls(None);
    let mut told = Vec::new();
    let done = harness.run_message(model, session, message, &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |event| {
        if let HarnessEvent::Warning { message } = event {
            told.push(message.clone());
        }
    });
    (done.map(|done| done.answer), told)
}

fn sent(place: &Place, name: &str, bytes: &[u8]) -> Vec<ImageRef> {
    let path = place.0.join(name);
    std::fs::write(&path, bytes).unwrap();
    vec![ImageRef { path, mime: "image/png".into(), name: name.into(), ..Default::default() }]
}

#[test]
fn one_damaged_picture_neither_ends_the_conversation_nor_takes_the_good_ones_along() {
    let place = Place::new();
    std::fs::write(place.0.join("project/half.png"), b"\x89PNG\r\n\x1a\ndamaged").unwrap();
    std::fs::write(place.0.join("project/whole.png"), WHOLE).unwrap();
    let mut session = Session::create(place.0.join("sessions"), "one").unwrap();
    ask(&place, &mut session, &Opens::new(&[]), Message::user_with_images("Look", sent(&place, "mine.png", WHOLE))).0.unwrap();

    let model = Opens::new(&["whole.png", "half.png"]);
    let (answer, told) = ask(&place, &mut session, &model, Message::user("Compare them"));
    assert_eq!(answer.unwrap(), "Seen.");
    assert_eq!(model.got(), [vec!["mine.png"], vec!["mine.png", "whole.png"], vec!["mine.png", "whole.png", "half.png"], vec!["mine.png", "whole.png"]]);
    assert!(matches!(&told[..], [one] if one.contains("could not open a picture") && one.contains("half.png")), "{told:?}");

    // It is not tried again, also not after the conversation was closed. Another model may open it.
    let mut session = Session::load_file(session.path()).unwrap();
    let model = Opens::new(&[]);
    let (answer, told) = ask(&place, &mut session, &model, Message::user("And now?"));
    assert_eq!((answer.unwrap().as_str(), told.len()), ("Seen.", 0));
    assert_eq!(model.got(), [["mine.png", "whole.png"]]);
    assert!(model.asked.lock().unwrap()[0].iter().any(|m| matches!(m, Message::Tool { content, .. } if content.contains("[Image half.png: it could not be opened"))));
    session.next_model("another-model");
    let model = Opens::new(&[]);
    ask(&place, &mut session, &model, Message::user("And you?")).0.unwrap();
    assert_eq!(model.got()[0].len(), 3);
}

#[test]
fn a_message_with_a_damaged_picture_is_refused_and_the_next_one_goes_on_without_it() {
    let place = Place::new();
    let mut session = Session::create(place.0.join("sessions"), "two").unwrap();
    ask(&place, &mut session, &Opens::new(&[]), Message::user_with_images("Look", sent(&place, "good.png", WHOLE))).0.unwrap();
    // Nothing shows from outside that something in the middle of the file is wrong.
    let inside = [&WHOLE[..12], b"damaged", &WHOLE[12..]].concat();
    for (name, bytes, asked) in [("half.png", &b"\x89PNG\r\n\x1a\ndamaged"[..], 1), ("inside.png", &inside[..], 2)] {
        let model = Opens::new(&[]);
        let refused = ask(&place, &mut session, &model, Message::user_with_images("And this?", sent(&place, name, bytes))).0.unwrap_err();
        assert!(eva_harness::refused_images(&refused) && eva_harness::damaged_picture(&refused), "{refused}");
        assert_eq!(model.got().len(), asked, "{name}");
        let model = Opens::new(&[]);
        let (answer, told) = ask(&place, &mut session, &model, Message::user("Then without it"));
        assert_eq!(answer.unwrap(), "Seen.", "{name}");
        assert_eq!(model.got().last().unwrap()[..], ["good.png"], "{name}");
        assert!(matches!(&told[..], [one] if one.contains(name) && !one.contains("good.png")), "{told:?}");
    }
}

#[test]
fn when_pictures_no_longer_fit_several_go_at_once_and_the_history_stays() {
    let place = Place::new();
    let names: Vec<&'static str> = (0..36).map(|n| &*format!("{n}.png").leak()).collect();
    for name in &names {
        std::fs::write(place.0.join("project").join(name), [WHOLE, name.as_bytes()].concat()).unwrap();
    }
    let mut session = Session::create(place.0.join("sessions"), "many").unwrap();
    let model = Opens::new(&names);
    ask(&place, &mut session, &model, Message::user("Open them all")).0.unwrap();
    let got = model.got();
    assert!(got.iter().all(|pictures| pictures.len() <= 20));
    assert_eq!(got.last().unwrap().last().unwrap(), "35.png");
    // What a service keeps of the conversation holds as long as its beginning stays the same.
    let changed = got.windows(2).filter(|two| !two[1].starts_with(&two[0])).count();
    assert!((1..=2).contains(&changed), "the beginning changed {changed} times");
}
