//! Read the advertised model IDs from a server on the Eva host.
//! Never send a key, a test prompt, or arbitrary paths to the supplied address.
use crate::LocalError;
use eva_endpoints::{listed, normalise_address, parse_json, Transport, UreqTransport};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct LocalModels {
    pub base: String,
    pub models: Vec<eva_endpoints::ListedModel>,
}

pub fn check(address: &str) -> Result<LocalModels, LocalError> {
    check_with(&UreqTransport, address)
}

pub fn loopback_base(address: &str) -> Result<String, LocalError> {
    let invalid = || LocalError::BadRequest(
        "Enter a port or a local server address such as http://localhost:1234/v1.".into(),
    );
    let input = address.trim();
    let address = match input.parse::<u16>() {
        Ok(port) if port != 0 => format!("http://127.0.0.1:{port}"),
        _ => input.to_owned(),
    };
    // normalise_address restricts plain HTTP to loopback. HTTPS providers
    // and servers requiring a secret belong in the explicit account flow.
    let normalized = normalise_address(&address).map_err(|_| invalid())?;
    let host = normalized.strip_prefix("http://").ok_or_else(invalid)?;
    let (authority, path) = host.split_once('/').unwrap_or((host, ""));
    if !matches!(path, "" | "v1") || authority.is_empty() {
        return Err(invalid());
    }
    Ok(format!("http://{authority}/v1"))
}

fn check_with(transport: &dyn Transport, address: &str) -> Result<LocalModels, LocalError> {
    let base = loopback_base(address)?;
    let response = transport.request(
        "GET", &format!("{base}/models"), &BTreeMap::new(), None, Duration::from_secs(4),
    );
    match response.status {
        200 => {}
        401 | 403 => return Err(LocalError::Conflict(
            "This server needs a key. Choose Add an account in Models.".into(),
        )),
        _ => return Err(LocalError::Conflict(
            "No model list at this address. Check the server and port.".into(),
        )),
    }
    let mut models = parse_json(&response.body)
        .and_then(|v| listed(&v))
        .ok_or_else(|| LocalError::Conflict("This server did not return an OpenAI model list.".into()))?;
    let mut seen = HashSet::new();
    models.retain(|model| {
        let id = &model.id;
        !id.is_empty() && id.len() <= 160 && id.trim() == id
            && !id.chars().any(char::is_control) && !id.contains("://")
            && !id.to_ascii_lowercase().starts_with("sk-")
            && !id.to_ascii_lowercase().starts_with("bearer ")
            && seen.insert(id.clone())
    });
    models.truncate(1024);
    if models.is_empty() {
        return Err(LocalError::Conflict("Load a model in your server and check again.".into()));
    }
    Ok(LocalModels { base, models })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_endpoints::HttpResponse;

    struct Server(u16);
    impl Transport for Server {
        fn request(&self, method: &str, url: &str, headers: &BTreeMap<String, String>,
            body: Option<&[u8]>, _: Duration) -> HttpResponse {
            assert_eq!(method, "GET");
            assert_eq!(url, "http://127.0.0.1:8080/v1/models");
            assert!(headers.is_empty() && body.is_none());
            HttpResponse {
                status: self.0,
                headers: BTreeMap::new(),
                body: br#"{"data":[{"id":"demo/large:latest","private":"hidden"},{"id":"demo/large:latest"},{"id":"sk-hidden"}]}"#.to_vec(),
            }
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool { panic!("no port sweep") }
    }

    #[test]
    fn local_server_uses_only_the_reviewed_loopback_model_list() {
        for input in ["8080", "127.0.0.1:8080", "http://127.0.0.1:8080/v1/models"] {
            let result = check_with(&Server(200), input).unwrap();
            assert_eq!(result.base, "http://127.0.0.1:8080/v1");
            assert_eq!(result.models.len(), 1);
            assert_eq!(result.models[0].id, "demo/large:latest");
            assert!(!serde_json::to_string(&result).unwrap().contains("hidden"));
        }
        for input in ["0", "https://example.com", "http://example.com/v1",
            "localhost:8080/private", "http://user@localhost", "localhost:8080?key=hidden"] {
            assert!(matches!(check_with(&Server(200), input), Err(LocalError::BadRequest(_))));
        }
        for status in [0, 301, 401, 403, 500] {
            assert!(matches!(check_with(&Server(status), "8080"), Err(LocalError::Conflict(_))));
        }
    }
}
