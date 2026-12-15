//! Synthetic, in-memory preferences for the preview's one paired project.
//! No network, server settings, credentials or notes.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Demo {
    flags: Option<(bool, bool)>,
    check: Option<(String, Instant)>,
    serial: u64,
}

impl Demo {
    pub(super) fn review(&mut self, input: Value) -> (&'static str, Value) {
        if input["machine"] != "gpu-box" || input["folder"] != "/home/remote/sample-workspace" {
            return (
                "404 Not Found",
                json!({"error": "In this preview, choose sample-workspace on gpu-box."}),
            );
        }
        let mut reply = json!({
            "machine":"gpu-box","target":"user@192.0.2.10","port":null,"folder":"/home/remote/sample-workspace",
            "entry_count":0,"preview":true,
        });
        if input.as_object().is_some_and(|o| o.len() == 2) {
            self.serial += 1;
            let id = format!("{:032x}", self.serial);
            reply["confirmation_id"] = json!(id);
            reply["expires_in_seconds"] = json!(120);
            self.check = Some((id, Instant::now()));
        } else {
            let valid = self.check.take().is_some_and(|(id, when)| {
                input["confirmation_id"] == id && when.elapsed() < Duration::from_secs(120)
            });
            if !valid {
                return ("409 Conflict", json!({"error":"Check the folder again."}));
            }
            let (Some(enabled), Some(auto)) = (
                input["enabled"].as_bool(),
                input["auto_practices"].as_bool(),
            ) else {
                return ("400 Bad Request", json!({"error":"Review both settings."}));
            };
            self.flags = Some((enabled, auto));
        }
        let (enabled, auto) = self.flags.unwrap_or_default();
        reply["exists"] = json!(self.flags.is_some());
        reply["enabled"] = json!(enabled);
        reply["auto_practices"] = json!(auto);
        ("200 OK", reply)
    }
}
