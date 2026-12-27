//! Puts streamed pieces of tool calls together.
//!
//! Servers number, name and repeat the pieces in different ways. A new id is always a new call,
//! and a name or an id that comes again is never added to itself.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::message::ToolCall;

/// One piece of a tool call, as it arrives.
#[derive(Debug, Default)]
pub(super) struct CallPiece {
    pub index: Option<usize>,
    pub id: String,
    pub name: String,
    pub arguments: String,
    pub signature: Option<String>,
}

#[derive(Default)]
pub(super) struct Calls {
    open: Vec<CallPiece>,
}

impl Calls {
    pub(super) fn add(&mut self, piece: CallPiece) {
        let Some(at) = self.place(&piece) else {
            self.open.push(piece);
            return;
        };
        let call = &mut self.open[at];
        if call.id.is_empty() {
            call.id = piece.id;
        }
        if piece.name.starts_with(&call.name) {
            // The whole name again, or the name so far.
            call.name = piece.name;
        } else {
            call.name.push_str(&piece.name);
        }
        call.arguments.push_str(&piece.arguments);
        if piece.signature.is_some() {
            call.signature = piece.signature;
        }
    }

    /// Some servers send one without anything in it beside a text.
    fn is_blank(call: &CallPiece) -> bool {
        call.id.is_empty() && call.name.is_empty() && call.arguments.is_empty()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.open.iter().all(Self::is_blank)
    }

    pub(super) fn are_whole(&self) -> bool {
        self.open.iter().all(|call| Self::is_blank(call) || is_object(&call.arguments))
    }

    /// The arguments of the call that is being written, and how to shorten them.
    pub(super) fn newest(&mut self) -> Option<&mut String> {
        self.open.last_mut().map(|call| &mut call.arguments)
    }

    /// The call `piece` belongs to, or `None` when it starts a new one.
    fn place(&self, piece: &CallPiece) -> Option<usize> {
        if !piece.id.is_empty() {
            let same = |call: &CallPiece| call.id == piece.id && (piece.index.is_none() || call.index == piece.index);
            if let Some(at) = self.open.iter().rposition(same) {
                return Some(at);
            }
        }
        let at = match piece.index {
            Some(_) => self.open.iter().rposition(|call| call.index == piece.index)?,
            None => self.open.len().checked_sub(1)?,
        };
        let call = &self.open[at];
        // A new call says its name. A new id alone only marks another piece.
        let other_id = !piece.name.is_empty() && !piece.id.is_empty() && !call.id.is_empty();
        let next_object = !piece.name.is_empty() && piece.arguments.trim_start().starts_with('{') && is_object(&call.arguments);
        (!other_id && !next_object).then_some(at)
    }

    /// The finished calls. When the answer limit `cut_off` the reply, empty arguments of the last
    /// call stay empty, so the model is told that this call did not arrive.
    pub(super) fn finish(mut self, cut_off: bool) -> Vec<ToolCall> {
        self.open.retain(|call| !Self::is_blank(call));
        self.open.sort_by_key(|call| call.index);
        let last = self.open.len().saturating_sub(1);
        let mut done: Vec<ToolCall> = Vec::new();
        for (at, call) in self.open.into_iter().enumerate() {
            let taken = call.id.is_empty() || done.iter().any(|other| other.id == call.id);
            done.push(ToolCall {
                id: if taken { new_id() } else { call.id },
                name: call.name,
                arguments: if call.arguments.trim().is_empty() && !(cut_off && at == last) { "{}".into() } else { call.arguments },
                provider_data: call.signature,
            });
        }
        done
    }
}

pub(super) fn is_object(arguments: &str) -> bool {
    matches!(serde_json::from_str(arguments), Ok(Value::Object(_)))
}

/// An id for a call that came without one. Nine letters or digits is what the strictest server takes.
fn new_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    short_id(&format!("{now}-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)))
}

/// `id` itself when it already is nine letters or digits, else nine that always stand for `id`.
pub(super) fn short_id(id: &str) -> String {
    if id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return id.to_string();
    }
    const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    // FNV-1a: only spreads ids apart, it protects nothing.
    let mut hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (0..9)
        .map(|_| {
            let digit = DIGITS[(hash % 62) as usize];
            hash /= 62;
            char::from(digit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(index: Option<usize>, id: &str, name: &str, arguments: &str) -> CallPiece {
        CallPiece { index, id: id.into(), name: name.into(), arguments: arguments.into(), signature: None }
    }

    fn joined(pieces: Vec<CallPiece>) -> Vec<(String, String)> {
        let mut calls = Calls::default();
        pieces.into_iter().for_each(|piece| calls.add(piece));
        calls.finish(false).into_iter().map(|call| (call.name, call.arguments)).collect()
    }

    fn two_reads() -> Vec<(String, String)> {
        vec![("read".into(), r#"{"path":"a"}"#.into()), ("read".into(), r#"{"path":"b"}"#.into())]
    }

    #[test]
    fn two_calls_stay_two_calls_however_the_server_marks_them() {
        let (a, b) = (r#"{"path":"a"}"#, r#"{"path":"b"}"#);
        for (label, pieces) in [
            ("indexes", vec![piece(Some(0), "x", "read", a), piece(Some(1), "y", "read", b)]),
            ("ids only", vec![piece(None, "x", "read", a), piece(None, "y", "read", b)]),
            ("every index 0", vec![piece(Some(0), "x", "read", a), piece(Some(0), "y", "read", b)]),
            ("no index and no id", vec![piece(None, "", "read", a), piece(None, "", "read", b)]),
            ("index 0 and no id", vec![piece(Some(0), "", "read", a), piece(Some(0), "", "read", b)]),
            ("wrong order", vec![piece(Some(1), "y", "read", b), piece(Some(0), "x", "read", a)]),
            ("pieces in turns", vec![
                piece(Some(0), "x", "read", r#"{"path":"#), piece(Some(1), "y", "read", r#"{"path":"#),
                piece(Some(0), "", "", r#""a"}"#), piece(Some(1), "", "", r#""b"}"#),
            ]),
            ("id and name on every piece", vec![
                piece(None, "x", "read", r#"{"path":"#), piece(None, "x", "read", r#""a"}"#),
                piece(None, "y", "read", r#"{"path":"#), piece(None, "y", "read", r#""b"}"#),
            ]),
            ("a new id on every piece", vec![
                piece(Some(0), "x1", "read", ""), piece(Some(0), "x2", "", a),
                piece(Some(1), "y1", "read", ""), piece(Some(1), "y2", "", b),
            ]),
            ("an index on the first piece only", vec![
                piece(Some(0), "x", "read", ""), piece(None, "x", "", a),
                piece(Some(1), "y", "read", ""), piece(None, "y", "", b),
            ]),
        ] {
            assert_eq!(joined(pieces), two_reads(), "{label}");
        }
    }

    #[test]
    fn a_name_is_joined_from_pieces_but_never_doubled() {
        for names in [["read_file", "read_file"], ["read_", "file"], ["read_", "read_file"], ["read_file", ""]] {
            let calls = joined(vec![piece(Some(0), "x", names[0], ""), piece(Some(0), "", names[1], "{}")]);
            assert_eq!(calls, vec![("read_file".to_string(), "{}".to_string())], "{names:?}");
        }
    }

    #[test]
    fn an_empty_entry_beside_a_text_is_no_call() {
        let mut calls = Calls::default();
        calls.add(piece(Some(0), "", "", ""));
        assert!(calls.is_empty() && calls.are_whole());
        calls.add(piece(Some(1), "x", "list", "{\"a\""));
        assert!(!calls.is_empty() && !calls.are_whole());
    }

    #[test]
    fn empty_arguments_are_an_empty_object_unless_the_reply_was_cut_off() {
        for (cut_off, arguments) in [(false, "{}"), (true, "")] {
            let mut calls = Calls::default();
            calls.add(piece(Some(0), "x", "list", ""));
            calls.add(piece(Some(1), "y", "list", ""));
            calls.add(piece(Some(2), "", "", ""));
            let done: Vec<String> = calls.finish(cut_off).into_iter().map(|call| call.arguments).collect();
            // Only the last call can have been cut off.
            assert_eq!(done, ["{}", arguments]);
        }
    }

    #[test]
    fn every_call_gets_an_id_of_its_own() {
        let mut calls = Calls::default();
        for (index, id) in ["", "", "same", "same"].into_iter().enumerate() {
            calls.add(piece(Some(index), id, "list", "{}"));
        }
        let ids: std::collections::BTreeSet<String> = calls.finish(false).into_iter().map(|call| call.id).collect();
        assert_eq!(ids.len(), 4, "{ids:?}");
        assert!(ids.contains("same"));
    }

    #[test]
    fn a_short_id_is_stable_and_keeps_an_id_that_already_fits() {
        assert_eq!(short_id("abcDEF123"), "abcDEF123");
        let short = short_id("call_0123456789");
        assert_eq!(short, short_id("call_0123456789"));
        assert_ne!(short, short_id("call_0123456788"));
        assert!(short.len() == 9 && short.bytes().all(|b| b.is_ascii_alphanumeric()));
    }
}
