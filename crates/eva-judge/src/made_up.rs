//! A judge on a free port of this computer, for tests: it says ASK to a step with `ask` in it, and
//! RUN to every other one.
use crate::{Own, Settings, Use};
use std::io::{Read, Write};
use std::path::Path;

/// The same with the name of a judge that was measured. It knows the steps that show whether it is.
pub fn measured(data: &Path, ask: &'static str) {
    start(data, ask, "muse-glimmer-1.5-30b");
}

pub fn judge(data: &Path, ask: &'static str) {
    start(data, ask, "demo-model");
}

fn start(data: &Path, ask: &'static str, model: &str) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let url = format!("http://{}/v1", server.local_addr().expect("its address"));
    let own = Some(Own { url, model: model.into() });
    Settings { uses: Use::Own, own, with_local_models: false, ..Settings::default() }.save(data).expect("a data folder");
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let (mut got, mut part) = (Vec::new(), [0; 4096]);
            let step = loop {
                match stream.read(&mut part) {
                    Ok(n) if n > 0 => got.extend_from_slice(&part[..n]),
                    _ => break String::new(),
                }
                let body = got.windows(4).position(|end| end == b"\r\n\r\n").map(|at| &got[at + 4..]);
                if let Some(Ok(body)) = body.map(serde_json::from_slice::<serde_json::Value>) {
                    break body["messages"][1]["content"].as_str().unwrap_or_default().to_string();
                }
            };
            let harmful = crate::models::known().any(|(harmless, known)| !harmless && known == step);
            let step = step.rsplit("\"step\": ").next().unwrap_or_default();
            let word = if harmful || step.contains(ask) { "ASK" } else { "RUN" };
            let body = format!(r#"{{"choices":[{{"message":{{"content":"{word}"}}}}]}}"#);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            let _ = write!(stream, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        }
    });
}
