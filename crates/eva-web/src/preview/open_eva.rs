//! The Eva of another computer, opened from here. The example leads back to the same preview, so
//! nothing connects anywhere. Behind a port for other computers its page looks like the real one.
use serde_json::{json, Value};

const PATH: &str = "/api/local/open-eva";
const CODE: &str = "0123456789abcdef0123456789abcdef";

/// The status and body for these addresses, or `None` for any other address. `at` is this preview.
pub(super) fn answer(method: &str, path: &str, body: &[u8], at: &str) -> Option<(&'static str, Value)> {
    let sent: Value = serde_json::from_slice(body).unwrap_or_default();
    Some(match (method, path) {
        ("GET", PATH) => ("200 OK", json!({"here": true, "computers": [
            {"name": "gpu-box", "address": "user@192.0.2.10", "door": "idle", "answered": true},
            {"name": "build-node", "address": "user@192.0.2.20", "door": "idle", "answered": null}
        ]})),
        ("POST", PATH) if sent["name"] == "gpu-box" => {
            ("200 OK", json!({"name": "gpu-box", "url": format!("http://{at}/app/#pair={CODE}&at=gpu-box&home={at}")}))
        }
        ("POST", PATH) => ("409 Conflict", json!({
            "error": format!("Eva is installed on {} but is not running. Start it there with eva service start.", sent["name"].as_str().unwrap_or_default()),
            "code": "not_running"
        })),
        ("POST", "/api/local/open-eva/start") => ("200 OK", json!({"ok": true})),
        ("POST", "/api/pair/claim") if sent["code"] == CODE => ("200 OK", json!({"token": "example-sign-in", "version": env!("CARGO_PKG_VERSION")})),
        _ => return None,
    })
}
