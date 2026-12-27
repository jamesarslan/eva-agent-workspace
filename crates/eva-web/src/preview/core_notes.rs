//! Made-up core notes for the preview, kept in memory with the last change to undo.
use serde_json::{json, Value};

pub(super) struct Demo {
    notes: Vec<Value>,
    undo: Option<(u32, Vec<Value>)>,
    serial: u32,
}

impl Default for Demo {
    fn default() -> Self {
        let note = |key: &str, value: &str, category: &str, origin: &str| {
            json!({"key":key,"value":value,"category":category,"origin":origin,"updated_at":"2026-12-14T12:00:00Z",
                "in_prompt":true,"protected":false})
        };
        Self {
            notes: vec![
                note("releases", "Never publish without a review.", "constraint", "owner"),
                note("reply style", "Short answers with the result first.", "style", "agent"),
            ],
            undo: None,
            serial: 0,
        }
    }
}

impl Demo {
    pub(super) fn answer(&mut self, method: &str, key: &str, input: &Value) -> (&'static str, Value) {
        let known = self.notes.iter().position(|n| n["key"] == key);
        let before = self.notes.clone();
        match (method, known) {
            ("GET" | "HEAD", _) => return ("200 OK", json!({"notes":self.notes,"left_out":0})),
            ("POST", _) if key == "undo" => {
                let Some((_, notes)) = self.undo.take_if(|(id, _)| input["id"] == id.to_string()) else {
                    return ("409 Conflict", json!({"error":"This change was already undone, or is too old to undo."}));
                };
                self.notes = notes;
                return ("200 OK", json!({"ok":true}));
            }
            ("PUT", _) if !key.is_empty() => {
                let note = json!({"key":key,"value":input["value"],"category":input["category"],"origin":"owner",
                    "updated_at":"2026-12-14T12:00:00Z","in_prompt":true,"protected":false});
                match known {
                    Some(i) => self.notes[i] = note,
                    None => self.notes.push(note),
                }
            }
            ("DELETE", Some(i)) => drop(self.notes.remove(i)),
            _ => return ("404 Not Found", json!({"error":"This note is no longer there. Reload the list."})),
        }
        self.serial += 1;
        self.undo = Some((self.serial, before));
        ("200 OK", json!({"ok":true,"undo":self.serial.to_string()}))
    }
}
