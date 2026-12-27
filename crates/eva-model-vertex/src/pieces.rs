//! Puts the pieces of a streamed function call together.
//!
//! With `streamFunctionCallArguments` Google sends a call while the model writes it: first its
//! name, then values with the place each one belongs to (`$.edits[0].path`), a long text in several
//! pieces, and at last a piece without `willContinue`. `$.tags[]` and `$.labels{}` say that this
//! list or object is there, also when it is empty.

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct PartialArg {
    #[serde(default, rename = "jsonPath")]
    path: String,
    #[serde(default, rename = "stringValue")]
    text: Option<String>,
    #[serde(default, rename = "numberValue")]
    number: Option<Value>,
    #[serde(default, rename = "boolValue")]
    yes: Option<bool>,
}

/// One step of a path.
#[derive(Debug, PartialEq)]
enum Step {
    Key(String),
    At(usize),
    /// The place is a list, or an object. Always the last step.
    List,
    Object,
}

/// Put one piece into `arguments`. False when its place makes no sense: then nobody knows what
/// the model wrote, and the call must not run.
pub(crate) fn put(arguments: &mut Value, piece: PartialArg) -> bool {
    let Some(steps) = steps(&piece.path) else { return false };
    let mut place = arguments;
    for step in steps {
        let Some(next) = walk(place, step) else { return false };
        place = next;
    }
    match (piece.text, piece.number, piece.yes) {
        (Some(more), _, _) => match place {
            Value::String(text) => text.push_str(&more),
            Value::Null => *place = Value::String(more),
            _ => return false,
        },
        (_, Some(number), _) => *place = number,
        (_, _, Some(yes)) => *place = Value::Bool(yes),
        // `nullValue`, or only the word that a list or an object is there.
        _ => {}
    }
    true
}

fn walk(place: &mut Value, step: Step) -> Option<&mut Value> {
    if place.is_null() {
        *place = match step {
            Step::Key(_) | Step::Object => Value::Object(Map::new()),
            Step::At(_) | Step::List => Value::Array(Vec::new()),
        };
    }
    match step {
        Step::Key(key) => Some(place.as_object_mut()?.entry(key).or_insert(Value::Null)),
        Step::At(index) => {
            let list = place.as_array_mut()?;
            if index == list.len() {
                list.push(Value::Null);
            }
            list.get_mut(index)
        }
        Step::List => place.is_array().then_some(place),
        Step::Object => place.is_object().then_some(place),
    }
}

/// `$.edits[0].path`, `$['a key'][1]`, `$.tags[]` or `$.labels{}` as steps.
fn steps(path: &str) -> Option<Vec<Step>> {
    let mut rest = path.strip_prefix('$')?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        let step;
        (step, rest) = match (rest, rest.strip_prefix('.')) {
            ("[]", _) => (Step::List, ""),
            ("{}", _) => (Step::Object, ""),
            (_, Some(name)) => {
                let end = name.find(['.', '[', '{']).unwrap_or(name.len());
                (Step::Key(name[..end].to_string()), &name[end..])
            }
            _ => in_brackets(rest.strip_prefix('[')?)?,
        };
        steps.push(step);
    }
    Some(steps)
}

/// What follows a `[`: a number, or a key in quotes.
fn in_brackets(inside: &str) -> Option<(Step, &str)> {
    let Some(quote) = inside.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
        let (number, rest) = inside.split_once(']')?;
        return Some((Step::At(number.parse().ok()?), rest));
    };
    let mut key = String::new();
    let mut chars = inside[1..].char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => key.push(chars.next()?.1),
            c if c == quote => return Some((Step::Key(key), inside[at + 2..].strip_prefix(']')?)),
            c => key.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn joined(pieces: Value) -> Option<Value> {
        let mut arguments = json!({});
        let pieces: Vec<PartialArg> = serde_json::from_value(pieces).unwrap();
        pieces.into_iter().all(|piece| put(&mut arguments, piece)).then_some(arguments)
    }

    /// The pieces as Google sent them for a call with nested lists and objects.
    #[test]
    fn a_nested_call_comes_together() {
        let call = joined(json!([
            {"jsonPath": "$.edits[0].all", "boolValue": true},
            {"jsonPath": "$.edits[0].count", "numberValue": 3},
            {"jsonPath": "$.edits[0].new", "stringValue": "line 1 \"\n", "willContinue": true},
            {"jsonPath": "$.edits[0].new", "stringValue": "line 2 \\", "willContinue": true},
            {"jsonPath": "$.edits[0].new", "stringValue": ""},
            {"jsonPath": "$.edits[0].note", "nullValue": null},
            {"jsonPath": "$.edits[0].ratio", "numberValue": 0.5},
            {"jsonPath": "$.edits[1].old", "stringValue": ""},
            {"jsonPath": "$.edits[1]{}"},
            {"jsonPath": "$.labels.deep.er[0]", "numberValue": 1},
            {"jsonPath": "$.labels.deep.er[1][0]", "numberValue": 2},
            {"jsonPath": "$.labels.deep.er[1][1]", "numberValue": 3},
            {"jsonPath": "$.labels.deep.er[2]{}"},
            {"jsonPath": "$.tags[]"},
            {"jsonPath": "$['a.b'][\"it's \\\"one\\\"\"]", "numberValue": 4}
        ]));
        assert_eq!(call.unwrap(), json!({
            "edits": [{"all": true, "count": 3, "new": "line 1 \"\nline 2 \\", "note": null, "ratio": 0.5}, {"old": ""}],
            "labels": {"deep": {"er": [1, [2, 3], {}]}}, "tags": [], "a.b": {"it's \"one\"": 4}
        }));
    }

    #[test]
    fn a_piece_without_a_clear_place_spoils_the_call() {
        for wrong in [
            json!([{"jsonPath": "edits", "numberValue": 1}]),
            json!([{"jsonPath": "$.a[x]", "numberValue": 1}]),
            json!([{"jsonPath": "$.a[7]", "numberValue": 1}]),
            json!([{"jsonPath": "$['a", "numberValue": 1}]),
            json!([{"jsonPath": "$.a", "numberValue": 1}, {"jsonPath": "$.a.b", "numberValue": 1}]),
            json!([{"jsonPath": "$.a", "numberValue": 1}, {"jsonPath": "$.a", "stringValue": "x"}]),
            json!([{"jsonPath": "$.a", "stringValue": "x"}, {"jsonPath": "$.a[]"}]),
        ] {
            assert_eq!(joined(wrong.clone()), None, "{wrong}");
        }
    }
}
