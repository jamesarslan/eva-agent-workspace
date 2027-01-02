use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use eva_harness::line::Listening;
use eva_model_vertex::{shared_gcloud, TokenSource, VertexConfig};
use std::io::Cursor;
use std::sync::mpsc;
use std::time::Instant;

const SIGN_IN: &str = "Check Google Cloud application default sign-in on this computer.";
const TIMEOUT: &str = "Image generation timed out. Google may have processed the request.";
const MAX_RESPONSE: u64 = 12 * 1024 * 1024;

// A terminal or MCP caller may have a different sign-in environment.
// Only the saved reference may replace the default account.
fn reference<'a>(
    saved: Option<&'a Path>,
    inherited: Option<&Path>,
) -> Result<Option<&'a Path>, &'static str> {
    match (saved, inherited) {
        (None, Some(_)) => Err("The Google Cloud sign-in differs from the one selected in Models."),
        (Some(path), other) if Some(path) != other => Ok(Some(path)),
        _ => Ok(None),
    }
}

fn body(request: &Request) -> Value {
    // No transcript, tools, reference files, storage URIs or server-side state.
    json!({
        "contents":[{"role":"user","parts":[{"text":request.prompt}]}],
        "generationConfig":{
            "candidateCount":1,
            "responseModalities":["IMAGE"],
            "imageConfig":{
                "aspectRatio":request.aspect_ratio.as_deref().unwrap_or("1:1"),
                "imageSize":"1K",
                "imageOutputOptions":{"mimeType":"image/png"}
            }
        }
    })
}

pub(super) fn draw(
    settings: &Settings,
    request: &Request,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, &'static str> {
    let project = settings.project.clone();
    let model = settings.choice.model.vertex().ok_or(OFF)?;
    let adc_file = settings.adc_file.clone();
    let payload = body(request);
    let watch = Listening::default();
    let line = watch.line();
    let (send, receive) = mpsc::sync_channel(1);
    let started = Instant::now();
    std::thread::Builder::new().name("image-request".into()).spawn(move || {
        let reply = line.during(|| {
            let inherited = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS");
            let source = match reference(adc_file.as_deref(), inherited.as_deref().map(Path::new))? {
                Some(path) => eva_model_vertex::shared_gcloud_for_file(path),
                None => shared_gcloud(),
            };
            let token = source.access_token().map_err(|_| SIGN_IN)?;
            if line.is_stopped() { return Err(STOPPED); }
            let url = VertexConfig::new(&project, model).build_endpoint_url().map_err(|_| OFF)?;
            let base = url.strip_suffix(":streamGenerateContent?alt=sse").ok_or(OFF)?;
            let request = eva_harness::stream_agent(MAX_WAIT).post(&format!("{base}:generateContent"))
                .timeout(MAX_WAIT)
                .set("Authorization", &format!("Bearer {}", token.as_str()))
                .set("x-goog-user-project", &project)
                .set("Accept", "application/json");
            let response = match eva_harness::sent(|| request.send_json(&payload)) {
                Ok(response) if response.status() == 200 => response,
                Err(ureq::Error::Status(401, _)) => { source.invalidate(); return Err(SIGN_IN); }
                Err(ureq::Error::Status(403 | 404, _)) => return Err("Check image model access and billing in your Vertex AI project."),
                Err(ureq::Error::Status(429, _)) => return Err("Google's image service is at its limit. Try again later."),
                Err(ureq::Error::Status(400, _)) => return Err("Google did not accept the image request. Check the prompt and model settings."),
                _ => return Err("The image service did not answer. Check the connection before trying again."),
            };
            decode(response.into_reader())
        });
        let _ = send.send(reply);
    }).map_err(|_| FAILED)?;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(STOPPED);
        }
        if started.elapsed() >= MAX_WAIT {
            return Err(TIMEOUT);
        }
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(reply) => return reply,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(FAILED),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}

fn decode(input: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut buffer = vec![];
    input
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| FAILED)?;
    if buffer.len() as u64 > MAX_RESPONSE {
        return Err(FAILED);
    }
    let body: Value = serde_json::from_slice(&buffer).map_err(|_| FAILED)?;
    let candidate = &body["candidates"][0];
    if !body["promptFeedback"]["blockReason"].is_null()
        || candidate["finishReason"].as_str() != Some("STOP")
    {
        return Err(
            "The image model declined or did not finish this request. Try a different description.",
        );
    }
    let parts = candidate["content"]["parts"].as_array().ok_or(FAILED)?;
    let image = parts
        .iter()
        .filter(|p| p["thought"] != true)
        .map(|p| &p["inlineData"])
        .find(|p| p["mimeType"] == "image/png")
        .ok_or(FAILED)?;
    let bytes = STANDARD
        .decode(image["data"].as_str().ok_or(FAILED)?)
        .map_err(|_| FAILED)?;
    verify(&bytes)?;
    Ok(bytes)
}

// Validate the frame before staging it. Keep the provider's original PNG and
// provenance information. Reject animation, truncated data and oversized frames.
pub(super) fn verify(bytes: &[u8]) -> Result<(), &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err(FAILED);
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 24 * 1024 * 1024,
    });
    let mut reader = decoder.read_info().map_err(|_| FAILED)?;
    let info = reader.info();
    if info.animation_control.is_some() || info.width > 2048 || info.height > 2048 {
        return Err(FAILED);
    }
    let size = reader
        .output_buffer_size()
        .filter(|s| *s <= 16 * 1024 * 1024)
        .ok_or(FAILED)?;
    reader
        .next_frame(&mut vec![0u8; size])
        .map_err(|_| FAILED)?;
    reader.finish().map_err(|_| FAILED)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_client_environment_cannot_replace_the_chosen_cloud_reference() {
        let selected = Some(Path::new("selected.json"));
        let other = Some(Path::new("other.json"));
        assert_eq!(reference(None, None), Ok(None));
        assert!(reference(None, other).is_err());
        assert_eq!(reference(selected, selected), Ok(None));
        assert_eq!(reference(selected, other), Ok(selected));
        assert_eq!(reference(selected, None), Ok(selected));
    }

    #[test]
    fn one_png_only_without_context_or_unverified_media() {
        let req = Request::parse(&json!({"prompt":"A sunset","aspect_ratio":"3:2"})).unwrap();
        let data = body(&req);
        assert_eq!(
            data["generationConfig"]["imageConfig"]["aspectRatio"],
            "3:2"
        );
        assert_eq!(
            data["contents"],
            json!([{"role":"user","parts":[{"text":"A sunset"}]}])
        );
        let png = eva_visuals::render(
            &json!({"kind":"chart","title":"Hours","labels":["Mon"],"values":[1]}),
        )
        .unwrap()
        .bytes;
        let reply = |bytes: &[u8], reason: &str| {
            let raw = json!({"candidates":[{"finishReason":reason,"content":{"parts":[
                {"thought":true,"inlineData":{"mimeType":"image/png","data":"bad"}},
                {"inlineData":{"mimeType":"image/png","data":STANDARD.encode(bytes)}}
            ]}}]})
            .to_string();
            decode(raw.as_bytes())
        };
        assert_eq!(reply(&png, "STOP").unwrap(), png);
        assert!(reply(&png, "SAFETY").is_err());
        assert!(reply(&png[..48], "STOP").is_err());
        assert!(reply(b"fake", "STOP").is_err());
        assert!(decode(std::io::repeat(0)).is_err());
    }
}
