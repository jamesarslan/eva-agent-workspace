//! The conversation in a form that both services accept: it begins and ends with the person, every
//! call has one result right behind it, and no two calls share an id. A conversation can have begun
//! with another model, or have been shortened, so nothing of that is certain before.

use std::borrow::Cow;
use std::collections::HashSet;

use eva_harness::{ImageRef, Message, ToolCall};
use serde_json::Value;

use crate::kept::{self, Piece};

/// Both services take letters, digits, `_` and `-`, and OpenAI at most this many of them.
const LONGEST_ID: usize = 64;
const GO_ON: &str = "[Automatic note, not from the user] Go on.";
const NO_RESULT: &str = "There is no result: the call was not finished.";
const NOTHING: &str = "(no output)";

pub(crate) struct History<'a> {
    /// The instructions at the beginning.
    pub system: String,
    pub turns: Vec<Turn<'a>>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Turn<'a> {
    Person(Vec<Part<'a>>),
    Model(Vec<Said<'a>>),
    Results(Vec<Outcome<'a>>),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Part<'a> {
    Text(Cow<'a, str>),
    File(&'a ImageRef),
}

impl Part<'_> {
    /// The same part without a copy of its text.
    pub(crate) fn borrowed(&self) -> Part<'_> {
        match self {
            Part::Text(text) => Part::Text(text.as_ref().into()),
            Part::File(file) => Part::File(file),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Said<'a> {
    Text(Cow<'a, str>, Value),
    Call { id: String, name: &'a str, arguments: &'a str, about: Value },
    /// Thinking, as the service sent it.
    Whole(Value),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Outcome<'a> {
    pub id: String,
    /// Empty only beside a picture.
    pub content: Cow<'a, str>,
    /// Pictures that the tool showed.
    pub images: &'a [ImageRef],
    pub is_error: bool,
}

/// How a request tells the conversation.
#[derive(Clone, Copy)]
pub(crate) struct Telling<'s> {
    pub service: &'s str,
    /// With the thinking that this service wrote.
    pub thinking: bool,
    /// Calls and results as text. A request without tools may hold no others.
    pub calls_as_text: bool,
}

impl<'a> History<'a> {
    pub(crate) fn of(messages: &'a [Message], telling: Telling) -> Self {
        let first = messages.iter().position(|m| !matches!(m, Message::System { .. })).unwrap_or(messages.len());
        let instructions = messages[..first].iter().filter_map(|message| match message {
            Message::System { content } if !content.trim().is_empty() => Some(content.as_str()),
            _ => None,
        });
        let mut teller = Teller { telling, turns: Vec::new(), open: Vec::new(), ids: HashSet::new() };
        messages[first..].iter().for_each(|message| teller.tell(message));
        teller.finish(instructions.collect::<Vec<_>>().join("\n\n"))
    }
}

/// A picture of a tool outside of its result.
pub(crate) fn shown(image: &ImageRef) -> [Part<'_>; 2] {
    [Part::Text(image.shown_by_tool().into()), Part::File(image)]
}

struct Teller<'a, 's> {
    telling: Telling<'s>,
    turns: Vec<Turn<'a>>,
    /// The calls without a result so far: the id in the message, and the one that is sent.
    open: Vec<(&'a str, String)>,
    ids: HashSet<String>,
}

impl<'a> Teller<'a, '_> {
    fn tell(&mut self, message: &'a Message) {
        match message {
            Message::System { content } => self.person(content.as_str().into(), &[]),
            Message::User { content, images } => self.person(content.as_str().into(), images),
            Message::Assistant { content, tool_calls, provider_data, .. } => {
                self.close();
                let said = self.said(content, tool_calls, provider_data.as_deref());
                if !said.is_empty() {
                    self.turns.push(Turn::Model(said));
                }
            }
            Message::Tool { tool_call_id, name, content, is_error, images } => {
                let content = match content.as_str() {
                    blank if blank.trim().is_empty() => if images.is_empty() { NOTHING } else { "" },
                    content => content,
                };
                match self.open.iter().position(|(id, _)| id == tool_call_id) {
                    Some(at) => {
                        let id = self.open.remove(at).1;
                        self.result(Outcome { id, content: content.into(), images, is_error: *is_error });
                    }
                    None => {
                        self.close();
                        let mut parts = vec![Part::Text(format!("[The result of {name}]\n{content}").into())];
                        parts.extend(images.iter().flat_map(shown));
                        self.say(parts);
                    }
                }
            }
        }
    }

    fn person(&mut self, text: Cow<'a, str>, files: &'a [ImageRef]) {
        self.close();
        let mut parts: Vec<Part> = files.iter().map(Part::File).collect();
        // Neither service takes a text of blanks only.
        if !text.trim().is_empty() {
            parts.push(Part::Text(text));
        }
        self.say(parts);
    }

    fn say(&mut self, parts: Vec<Part<'a>>) {
        match self.turns.last_mut() {
            _ if parts.is_empty() => {}
            Some(Turn::Person(before)) => before.extend(parts),
            _ => self.turns.push(Turn::Person(parts)),
        }
    }

    fn result(&mut self, outcome: Outcome<'a>) {
        match self.turns.last_mut() {
            Some(Turn::Results(before)) => before.push(outcome),
            _ => self.turns.push(Turn::Results(vec![outcome])),
        }
    }

    /// Both services refuse a call without a result behind it.
    fn close(&mut self) {
        for (_, id) in std::mem::take(&mut self.open) {
            self.result(Outcome { id, content: NO_RESULT.into(), images: &[], is_error: true });
        }
    }

    fn said(&mut self, text: &'a str, calls: &'a [ToolCall], data: Option<&str>) -> Vec<Said<'a>> {
        let Telling { service, thinking, calls_as_text } = self.telling;
        let kept = (thinking && !calls_as_text).then(|| kept::unpack(service, data, text, calls.len())).flatten();
        let pieces = kept.unwrap_or_else(|| {
            let calls = (0..calls.len()).map(|at| Piece::Call(at, Value::Null));
            std::iter::once(Piece::Text(text.into(), Value::Null)).chain(calls).collect()
        });
        let said = pieces.into_iter().filter_map(|piece| {
            Some(match piece {
                Piece::Text(text, _) if text.trim().is_empty() => return None,
                Piece::Text(text, about) => Said::Text(text, about),
                Piece::Whole(whole) => Said::Whole(whole),
                Piece::Call(at, _) if calls_as_text => {
                    let ToolCall { name, arguments, .. } = &calls[at];
                    Said::Text(format!("[Called {name} with {arguments}]").into(), Value::Null)
                }
                Piece::Call(at, about) => {
                    let call = &calls[at];
                    let id = self.fresh(&call.id);
                    self.open.push((&call.id, id.clone()));
                    Said::Call { id, name: &call.name, arguments: &call.arguments, about }
                }
            })
        });
        let mut said: Vec<Said> = said.collect();
        // Behind the last thought there can have been a text of blanks only. Neither service takes a
        // reply that ends with a thought.
        while matches!(said.last(), Some(Said::Whole(_))) {
            said.pop();
        }
        said
    }

    /// An id that both services take and that no earlier call has. The same history always gets the
    /// same ids, because a changed one would make the thinking behind it worthless.
    fn fresh(&mut self, id: &str) -> String {
        let allowed = |c: char| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' };
        let mut plain: String = id.chars().map(allowed).take(LONGEST_ID).collect();
        if plain.is_empty() {
            plain = "call".into();
        }
        let mut fresh = plain.clone();
        for again in 2.. {
            if self.ids.insert(fresh.clone()) {
                break;
            }
            let end = format!("_{again}");
            fresh = format!("{}{end}", &plain[..plain.len().min(LONGEST_ID - end.len())]);
        }
        fresh
    }

    fn finish(mut self, system: String) -> History<'a> {
        self.close();
        let note = || Turn::Person(vec![Part::Text(GO_ON.into())]);
        // Neither service goes on with a reply that was begun.
        if matches!(self.turns.last(), None | Some(Turn::Model(_))) {
            self.turns.push(note());
        }
        if !matches!(self.turns[0], Turn::Person(_)) {
            self.turns.insert(0, note());
        }
        History { system, turns: self.turns }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Telling = Telling { service: "demo", thinking: true, calls_as_text: false };

    fn call(id: &str) -> ToolCall {
        ToolCall { id: id.into(), name: "read".into(), arguments: "{}".into(), provider_data: None }
    }

    fn calls(ids: &[&str]) -> Message {
        Message::assistant("", None, ids.iter().map(|id| call(id)).collect())
    }

    fn result(id: &str) -> Message {
        Message::tool_result(id, "read", format!("of {id}"), false)
    }

    fn sent_ids(turns: &[Turn]) -> Vec<Vec<String>> {
        turns.iter().map(|turn| match turn {
            Turn::Person(_) => vec!["person".into()],
            Turn::Model(said) => said.iter().filter_map(|said| match said {
                Said::Call { id, .. } => Some(id.clone()),
                _ => None,
            }).collect(),
            Turn::Results(all) => all.iter().map(|one| format!("{}={}", one.id, one.content)).collect(),
        }).collect()
    }

    #[test]
    fn ids_of_another_model_become_single_and_plain() {
        let messages = [
            Message::user("Go"), calls(&["call_0", "a.b"]), result("a.b"), result("call_0"), calls(&["call_0"]), result("call_0"),
        ];
        let history = History::of(&messages, PLAIN);
        assert_eq!(sent_ids(&history.turns), [
            vec!["person"], vec!["call_0", "a_b"], vec!["a_b=of a.b", "call_0=of call_0"], vec!["call_0_2"], vec!["call_0_2=of call_0"],
        ]);
        let long = "x".repeat(90);
        let messages = [Message::user("Go"), calls(&[&long, &long])];
        let History { turns, .. } = History::of(&messages, PLAIN);
        let ids = &sent_ids(&turns)[1];
        assert!(ids[0].len() == 64 && ids[1].len() == 64 && ids[1].ends_with("x_2"), "{ids:?}");
    }

    #[test]
    fn every_call_gets_its_result_and_a_lost_result_becomes_text() {
        let messages = [
            Message::system("Be brief."), Message::system(" "), Message::user("Go"), calls(&["a", "b"]), result("b"),
            Message::user("Stop"), result("a"), Message::assistant(" ", None, vec![]), Message::assistant("Done.", None, vec![]),
        ];
        let history = History::of(&messages, PLAIN);
        assert_eq!(history.system, "Be brief.");
        let Turn::Results(results) = &history.turns[2] else { panic!("{:?}", history.turns) };
        assert_eq!((results[0].id.as_str(), results[0].is_error), ("b", false));
        assert_eq!((results[1].id.as_str(), results[1].is_error, &*results[1].content), ("a", true, NO_RESULT));
        assert_eq!(history.turns[3], Turn::Person(vec![Part::Text("Stop".into()), Part::Text("[The result of read]\nof a".into())]));
        assert_eq!(history.turns[4], Turn::Model(vec![Said::Text("Done.".into(), Value::Null)]));
        assert_eq!(history.turns[5], Turn::Person(vec![Part::Text(GO_ON.into())]), "no reply stands at the end");
    }

    #[test]
    fn it_begins_with_the_person_and_needs_no_tools_when_there_are_none() {
        let messages = [calls(&["a"]), result("a")];
        let History { turns, .. } = History::of(&messages, PLAIN);
        assert_eq!(turns[0], Turn::Person(vec![Part::Text(GO_ON.into())]));
        assert_eq!(turns.len(), 3);
        let History { turns, .. } = History::of(&messages, Telling { calls_as_text: true, ..PLAIN });
        assert_eq!(turns[1], Turn::Model(vec![Said::Text("[Called read with {}]".into(), Value::Null)]));
        assert_eq!(turns[2], Turn::Person(vec![Part::Text("[The result of read]\nof a".into())]));
        assert_eq!(History::of(&[], PLAIN).turns.len(), 1);
    }
}
