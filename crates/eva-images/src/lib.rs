#![forbid(unsafe_code)]
//! A bounded, opt-in image battery. Only a text prompt goes to the image model.
//! Hosts choose the project and audiences. No caller can select an account,
//! endpoint, input file, delivery address or output path.

use eva_visuals::Rendered;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod antigravity;
mod codex;
mod settings;
#[cfg(test)]
mod tests;
mod vertex;
use settings::Settings;
pub use settings::{current, ready, save, Choice, Model};

pub const NAME: &str = "eva_generate_image";
pub const CONFIG: &str = "image-generation.json";
pub const GUIDE: &str = "Generate one original AI image from a text prompt, including realistic photos, scenes and detailed artwork. Use when the user wants an image. The prompt goes to the image provider chosen in Models and can use plan quota or incur charges. Never include secrets or private information. For charts, diagrams, tables or PDFs use eva_create_visual instead.";
pub const REPLY: &str = "For a requested AI image, realistic photo, scene or detailed artwork use eva_visual with exactly kind \"image\", prompt (a self-contained description, up to 2000 characters) and optional aspect_ratio (1:1, 3:2, 2:3, 16:9 or 9:16). This creates an original image with the selected image provider. Keep private details out of the prompt. Never use shapes as a substitute for a requested AI image.";
const OFF: &str = "AI images are off here. See eva batteries show image-generation.";
const STOPPED: &str = "Image generation stopped.";
const LIMIT: &str = "This computer has reached its daily image limit. It resets at midnight UTC.";
const INVALID: &str =
    "Give a prompt of 1 to 2000 characters and optionally a supported aspect ratio.";
const FAILED: &str = "The image model did not return a usable PNG. No image was attached.";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy)]
pub enum Audience {
    Native,
    Mcp,
    WhatsApp,
}

pub fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["prompt"],"properties":{
        "prompt":{"type":"string","maxLength":2000,"description":"What to depict, composition, lighting and style."},
        "aspect_ratio":{"type":"string","enum":["1:1","3:2","2:3","16:9","9:16"]}
    }})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    prompt: String,
    aspect_ratio: Option<String>,
}

impl Request {
    fn parse(args: &Value) -> Result<Self, &'static str> {
        let request: Self = Self::deserialize(args).map_err(|_| INVALID)?;
        let prompt = &request.prompt;
        if prompt.trim().is_empty()
            || prompt.chars().count() > 2000
            || prompt.chars().any(|c| c.is_control() && c != '\n')
            || !matches!(
                request.aspect_ratio.as_deref(),
                None | Some("1:1" | "3:2" | "2:3" | "16:9" | "9:16")
            )
        {
            return Err(INVALID);
        }
        if !eva_agent::secrets::spans(prompt).is_empty() {
            return Err("Leave secrets out of the image description.");
        }
        Ok(request)
    }
}

trait Host {
    fn settings(&self) -> Option<Settings>;
    fn reserve(&self, limit: u16) -> Result<(), &'static str>;
    fn draw(
        &self,
        settings: &Settings,
        request: &Request,
        cancel: &AtomicBool,
        current: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, &'static str>;
}

struct Computer<'a>(&'a Path);
impl Host for Computer<'_> {
    fn settings(&self) -> Option<Settings> {
        let path = self.0.join(CONFIG);
        let info = path.symlink_metadata().ok()?;
        if !self.0.is_absolute() || !info.is_file() || info.len() > 4096 {
            return None;
        }
        serde_json::from_reader(std::fs::File::open(path).ok()?.take(4097)).ok()
    }

    // One exclusive creation per attempt even across independent MCP processes.
    // Failed or uncertain replies still count. Never retry a billable call.
    fn reserve(&self, limit: u16) -> Result<(), &'static str> {
        const ERROR: &str = "Could not check the daily image limit.";
        let day = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ERROR)?
            .as_secs()
            / 86400;
        let dir = self.0.join("image-usage");
        std::fs::create_dir_all(&dir).map_err(|_| ERROR)?;
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(ERROR);
        }
        for slot in 0..limit {
            match std::fs::File::create_new(dir.join(format!("{day}-{slot}"))) {
                Ok(_) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(ERROR),
            }
        }
        Err(LIMIT)
    }
    fn draw(
        &self,
        settings: &Settings,
        request: &Request,
        cancel: &AtomicBool,
        current: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, &'static str> {
        let model = settings
            .choice
            .model
            .select(|candidate| ready(candidate, Some(&settings.project)))
            .ok_or("The selected image account is unavailable. Check sign-in under Models.")?;
        if cancel.load(Ordering::Acquire) {
            return Err(STOPPED);
        }
        if self.settings().as_ref() != Some(settings) || !current() {
            return Err(OFF);
        }
        match model {
            Model::Codex => codex::draw(request, cancel),
            Model::Antigravity => antigravity::draw(request, cancel),
            _ => vertex::draw(settings, request, cancel),
        }
    }
}

/// A structured reply may arrive long after the model saw its instructions.
/// Pin the choice (including its revision and private account reference) so
/// changing the grant cannot redirect an outstanding prompt to another account.
pub struct Grant(Settings);

impl Grant {
    pub fn read(home: &Path, audience: Audience) -> Option<Self> {
        Computer(home).settings().filter(|s| s.permits(audience)).map(Self)
    }

    pub fn current(&self, home: &Path) -> bool {
        Computer(home).settings().as_ref() == Some(&self.0)
    }

    pub fn reply(
        &self,
        home: &Path,
        spec: &Value,
        cancel: &AtomicBool,
        current: &dyn Fn() -> bool,
    ) -> Result<Rendered, &'static str> {
        if !self.current(home) {
            return Err(OFF);
        }
        draw(&Computer(home), &self.0, &reply_args(spec)?, cancel, current)
    }
}

/// A local configuration check, without generating a paid sample or signing in.
pub fn enabled(home: &Path, audience: Audience) -> bool {
    Grant::read(home, audience).is_some()
}

pub fn generate(
    home: &Path,
    audience: Audience,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Rendered, &'static str> {
    run(&Computer(home), audience, args, cancel)
}

fn run(
    host: &dyn Host,
    audience: Audience,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Rendered, &'static str> {
    let settings = host.settings().filter(|s| s.permits(audience)).ok_or(OFF)?;
    draw(host, &settings, args, cancel, &|| true)
}

fn draw(
    host: &dyn Host,
    settings: &Settings,
    args: &Value,
    cancel: &AtomicBool,
    current: &dyn Fn() -> bool,
) -> Result<Rendered, &'static str> {
    let request = Request::parse(args)?;
    if cancel.load(Ordering::Acquire) {
        return Err(STOPPED);
    }
    if !current() {
        return Err(OFF);
    }
    host.reserve(settings.choice.daily_limit)?;
    let bytes = host.draw(settings, &request, cancel, current)?;
    if cancel.load(Ordering::Acquire) {
        return Err(STOPPED);
    }
    if host.settings().as_ref() != Some(settings) || !current() {
        return Err(OFF);
    }
    vertex::verify(&bytes)?;
    Ok(Rendered {
        bytes,
        mime: "image/png",
        filename: "generated.png",
    })
}

fn reply_args(spec: &Value) -> Result<Value, &'static str> {
    let mut args = spec.as_object().cloned().ok_or(INVALID)?;
    if args.remove("kind").as_ref().and_then(Value::as_str) != Some("image") {
        return Err(INVALID);
    }
    Ok(Value::Object(args))
}

/// Structured reply for a phone or a CLI which cannot call tools itself.
pub fn reply(
    home: &Path,
    audience: Audience,
    spec: &Value,
    cancel: &AtomicBool,
) -> Result<Rendered, &'static str> {
    generate(home, audience, &reply_args(spec)?, cancel)
}
