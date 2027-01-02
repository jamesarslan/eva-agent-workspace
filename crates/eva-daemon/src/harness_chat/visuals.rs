//! Native Chat and Work share one local reply formatter. The model supplies
//! data only. Neither paths nor destinations are inputs to this tool.
use super::*;
use crate::artifacts_api::{delivered_from_validated, stage_visual, DeliveredArtifact};

pub(crate) use eva_mcp::visuals::NAME;
pub(crate) const PURPOSE: &str = "make a chart, picture, schedule or PDF";
pub(crate) const PROMPT: &str = "\nUse eva_create_visual for PDF documents, charts, schedule pictures and simple illustrations. Create one directly when it makes the answer easier to use. Prefer it to shell commands, font checks, browser rendering and jobs. Eva attaches its output here automatically. Do not link a path, repeat the render or send it elsewhere unless asked.";

type Attachments = Arc<Mutex<Vec<DeliveredArtifact>>>;

/// Check decoded fields before drawing. Once painted into pixels, text
/// cannot be masked by the normal output filter.
pub(crate) fn holds_secret(db: &EvaDb, args: &Value) -> bool {
    crate::secret_values::in_call(db, NAME, args)
        || eva_agent::secrets::any_text(args, &|text| !eva_agent::secrets::spans(text).is_empty())
}

pub(crate) fn tool(
    db: &EvaDb,
    delivered: &Attachments,
    lane_read_only: &Arc<AtomicBool>,
    can_send: bool,
) -> Box<dyn Tool> {
    Box::new(CreateVisual {
        db: db.clone(),
        delivered: Arc::clone(delivered),
        lane_read_only: Arc::clone(lane_read_only),
        created: Mutex::default(),
        can_send,
    })
}

struct CreateVisual {
    db: EvaDb,
    delivered: Attachments,
    lane_read_only: Arc<AtomicBool>,
    // Per turn, at most PER_MESSAGE successful calls. A model retry should
    // reuse the same attachment and the same reference for owner review.
    created: Mutex<Vec<(Value, ToolOutput)>>,
    can_send: bool,
}

impl Tool for CreateVisual {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        eva_visuals::GUIDE
    }

    fn parameters_schema(&self) -> Value {
        eva_visuals::schema()
    }

    fn kind(&self) -> ToolKind {
        // The only effect is formatting this particular reply. A separate
        // send_file request always goes through its own delivery checks.
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        match args["kind"].as_str() {
            Some("pdf") => "Making a PDF",
            Some("chart") => "Drawing a chart",
            Some("table") => "Drawing a table",
            _ => "Drawing a picture",
        }
        .into()
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if self.lane_read_only.load(Ordering::Relaxed) {
            return ToolOutput::err("The read-only backup model cannot create attachments.");
        }
        if holds_secret(&self.db, &args) {
            return ToolOutput::err("The content looks like it includes a secret. Leave it out.");
        }
        let mut created = self.created.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, result)) = created.iter().find(|(spec, _)| spec == &args) {
            return result.clone();
        }
        let file = match eva_visuals::render(&args) {
            Ok(file) => file,
            Err(reason) => return ToolOutput::err(reason),
        };
        let mut delivered = self.delivered.lock().unwrap_or_else(|e| e.into_inner());
        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("This reply was stopped.");
        }
        if delivered.len() >= crate::sent_files::PER_MESSAGE {
            return ToolOutput::err("This reply already has its limit of attachments.");
        }
        let Some(valid) = stage_visual(&self.db, &file) else {
            return ToolOutput::err("Eva could not save the attachment for this reply.");
        };
        let title = args["title"].as_str();
        delivered.push(delivered_from_validated(&valid, title));
        let mut message = format!(
            "Eva will attach {} to this reply. No other step is needed. No message was sent.",
            file.filename
        );
        if self.can_send {
            // Return a relative reference for send_file. Host paths and the
            // encoded file itself stay out of subsequent model requests.
            if let Some(folder) = valid.canonical_path.parent().and_then(Path::file_name) {
                message.push_str(&format!(
                    " Only for a separate, requested delivery, use send_file with path \"{}/{}\".",
                    folder.to_string_lossy(),
                    file.filename
                ));
            }
        }
        let result = ToolOutput::ok(message, format!("Created {}", file.filename));
        created.push((args, result.clone()));
        result
    }
}
