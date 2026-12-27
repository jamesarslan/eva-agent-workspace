//! The thinking of a reply, for the service that wrote it. Both services sign or encrypt it and
//! want it back unchanged and in its place. The text and the calls of the reply are in the message
//! already, so only their places are kept beside it.

use std::borrow::Cow;

use eva_harness::{kept_by, kept_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stands between two pieces of text in the reply that a person reads.
pub(crate) const BETWEEN: &str = "\n\n";

/// One part of a reply, in the order in which the service sent them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Place {
    /// So many bytes of the text, and what else the service said about them.
    Text(usize, Value),
    /// The next call, and what else the service said about it.
    Call(Value),
    /// This, word for word.
    Whole(Value),
}

/// The same, with the text and the calls of the message in their places.
#[derive(Debug, PartialEq)]
pub(crate) enum Piece<'a> {
    Text(Cow<'a, str>, Value),
    Call(usize, Value),
    Whole(Value),
}

/// `places` for `provider_data`. `None` when there is nothing in them that the message does not say.
pub(crate) fn pack(service: &str, mut places: Vec<Place>) -> Option<String> {
    // Neither service takes a reply that ends in the middle of its thinking.
    while matches!(places.last(), Some(Place::Whole(_))) {
        places.pop();
    }
    let says_more = |place: &Place| match place {
        Place::Text(_, about) | Place::Call(about) => !about.is_null(),
        Place::Whole(_) => true,
    };
    places.iter().any(says_more).then(|| serde_json::to_string(&places).ok()).flatten().map(|kept| kept_for(service, &kept))
}

/// The parts of a reply with this text and so many calls. `None` when nothing was kept for this
/// service, or when the message was changed since: what is left then is its text and its calls.
pub(crate) fn unpack<'a>(service: &str, data: Option<&str>, text: &'a str, calls: usize) -> Option<Vec<Piece<'a>>> {
    let places: Vec<Place> = serde_json::from_str(kept_by(data, service)?).ok()?;
    let (mut rest, mut spoke, mut called) = (text, false, 0);
    let mut pieces = Vec::with_capacity(places.len());
    for place in places {
        pieces.push(match place {
            Place::Text(bytes, about) => {
                if std::mem::replace(&mut spoke, true) {
                    rest = rest.strip_prefix(BETWEEN)?;
                }
                let (part, after) = rest.split_at_checked(bytes)?;
                rest = after;
                Piece::Text(part.into(), about)
            }
            Place::Call(about) => {
                called += 1;
                Piece::Call(called - 1, about)
            }
            Place::Whole(whole) => Piece::Whole(whole),
        });
    }
    (rest.is_empty() && called == calls).then_some(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn thought() -> Place {
        Place::Whole(json!({ "type": "thinking", "thinking": "Hm.", "signature": "c2ln" }))
    }

    #[test]
    fn a_reply_comes_back_in_its_order() {
        let places = vec![thought(), Place::Text(3, Value::Null), thought(), Place::Text(4, json!({ "id": "m" })), Place::Call(Value::Null)];
        let kept = pack("demo", places).unwrap();
        let pieces = unpack("demo", Some(&kept), "One\n\nTwo.", 1).unwrap();
        assert!(matches!(&pieces[0], Piece::Whole(whole) if whole["signature"] == "c2ln"));
        assert_eq!(pieces[1], Piece::Text("One".into(), Value::Null));
        assert_eq!(pieces[3], Piece::Text("Two.".into(), json!({ "id": "m" })));
        assert_eq!(pieces[4], Piece::Call(0, Value::Null));
    }

    #[test]
    fn a_changed_message_loses_its_thinking_and_nothing_else() {
        let kept = pack("demo", vec![thought(), Place::Text(5, Value::Null), Place::Call(Value::Null)]).unwrap();
        assert!(unpack("demo", Some(&kept), "Hello", 1).is_some());
        for (text, calls) in [("Hell", 1), ("Hello!", 1), ("Hello", 0), ("Hello", 2), ("Hällo", 1), ("", 1)] {
            assert_eq!(unpack("demo", Some(&kept), text, calls), None, "{text} {calls}");
        }
        assert_eq!(unpack("other", Some(&kept), "Hello", 1), None);
        assert_eq!(unpack("demo", Some("eva:demo:nonsense"), "Hello", 1), None);
        assert_eq!(unpack("demo", None, "Hello", 1), None);
    }

    #[test]
    fn a_reply_never_ends_in_the_middle_of_its_thinking() {
        assert_eq!(pack("demo", vec![thought()]), None);
        assert_eq!(pack("demo", vec![Place::Text(2, Value::Null), thought()]), None);
        assert_eq!(pack("demo", vec![Place::Text(2, Value::Null), Place::Call(Value::Null)]), None, "nothing to add");
    }
}
