use super::*;
use sha2::{Digest, Sha256};

impl SendFileTool {
    pub(super) fn whatsapp_names(&self) -> Vec<String> {
        if crate::memory::memory_owner(&self.cfg, &self.actor)
            && matches!(self.approval, PluginApprovalMode::Interactive(_))
            && (self.db.direct_chat || self.db.hub_chat)
            && !self.db.from_afar
        {
            self.db.whatsapp.names()
        } else {
            Vec::new()
        }
    }

    pub(super) fn whatsapp_pdf(
        &self,
        args: &Value,
        name: &str,
        place: &str,
        bytes: Vec<u8>,
        caption: Option<&str>,
    ) -> ToolOutput {
        let PluginApprovalMode::Interactive(ctx) = &self.approval else {
            return ToolOutput::err("Sending on WhatsApp requires an owner in chat.");
        };
        if self.whatsapp_names().is_empty() {
            return ToolOutput::err("No linked WhatsApp recipients are available for this chat.");
        }
        if !eva_files::is_pdf(&bytes)
            || !name.to_ascii_lowercase().ends_with(".pdf")
            || name.chars().any(char::is_control)
            || crate::job_files::text_holds_secret(&bytes)
            || caption.is_some_and(|c| c.chars().any(char::is_control))
        {
            return ToolOutput::err("Choose a PDF without secrets and a single-line caption.");
        }
        if let Some(title) = args.get("whatsapp_ready") {
            let ready = match self
                .db
                .whatsapp
                .prepare(&self.db, title.as_str().unwrap_or(""))
            {
                Ok(ready) => ready,
                Err(why) => return ToolOutput::err(why),
            };
            let label = format!("Prepare {name} as {title} for WhatsApp?");
            let hash = format!("{:x}", Sha256::digest(&bytes));
            let detail = format!("{label}\nFrom {place} · {} · {}\n{} may send this private copy to anyone on the list for seven days without another approval. This replaces any copy with the same title.",format_decimal_bytes(bytes.len() as u64),&hash[..12],ready.senders);
            if ctx.ask(ApprovalPrompt {
                tool: "send_file".into(),
                event_tool_name: "send_file".into(),
                title: label.clone(),
                action_label: label.clone(),
                summary: label,
                body: detail.clone(),
                detail,
                fingerprint: format!("prepare:{hash}:{}", canonical_json(args)),
                step_key: approval_step_key("send_file", args),
                session_allow: None,
                facts: card::Facts::new(Step::default(), ""),
            }) != ApprovalOutcome::Allow
            {
                return ToolOutput::err("No copy was prepared.");
            }
            if let Err(why) = ready.save(&bytes) {
                return ToolOutput::err(why);
            }
            self.db
                .append_audit(&self.actor, "whatsapp_pdf_ready", &hash);
            let text = format!(
                "{title} is ready for seven days. Use /pdfs on WhatsApp. No message was sent."
            );
            return ToolOutput::ok(text.clone(), text);
        }
        let Ok(names) = serde_json::from_value::<Vec<String>>(args["whatsapp"].clone()) else {
            return ToolOutput::err("Choose the saved WhatsApp names to send this PDF to.");
        };
        let delivery = match self.db.whatsapp.select(&names) {
            Ok(d) => d,
            Err(e) => return ToolOutput::err(e),
        };
        let size = format_decimal_bytes(bytes.len() as u64);
        let title = format!("Send {name} ({size}) on WhatsApp to {}", delivery.summary());
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let body = format!(
            "{title}\nFrom: {place}\nCaption: {}\nPDF fingerprint: {}",
            caption.unwrap_or("None"),
            &hash[..12]
        );
        let answer = ctx.ask(ApprovalPrompt {
            tool: "send_file".into(),
            event_tool_name: "send_file".into(),
            title: title.clone(),
            action_label: title.clone(),
            summary: title.clone(),
            body: body.clone(),
            detail: body,
            fingerprint: format!(
                "whatsapp:{hash}:{}:{}",
                delivery.summary(),
                canonical_json(args)
            ),
            step_key: approval_step_key("send_file", args),
            session_allow: None,
            facts: card::Facts::new(Step::default(), ""),
        });
        if answer != ApprovalOutcome::Allow {
            return ToolOutput::err("WhatsApp delivery was not approved. Nothing was sent.");
        }
        // Send the bytes the owner reviewed, never reopen a path after consent.
        match delivery.send(name, &bytes, caption) {
            Ok(names) => {
                self.db
                    .append_audit(&self.actor, "whatsapp_pdf_accepted", &hash);
                let text = format!("WhatsApp accepted {name} for {names}.");
                push_notice(&self.notices, MessageNotice::new("file_sent", text.clone()));
                ToolOutput::ok(text.clone(), text)
            }
            Err(e) => {
                self.db
                    .append_audit(&self.actor, "whatsapp_pdf_unconfirmed", &hash);
                ToolOutput::err(e)
            }
        }
    }
}
