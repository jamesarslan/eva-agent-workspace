//! Native Pure Rust TLS SMTP notification trigger hook (`~/.workbench-cli/notify.json`).
//! Uses `rustls` + `webpki-roots` + `base64` (already in the dependency tree) over SMTPS (port 465)
//! so interruptive explain-loop checkpoints and completions can email any inbox (e.g. Gmail App Password).

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use chrono::Utc;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde::{Deserialize, Serialize};

use crate::vault::{home_dir, load_secret};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NotifyConfig {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub from_email: String,
    pub to_email: String,
    #[serde(default)]
    pub password_file: String,
    #[serde(default = "default_vault_key")]
    pub vault_key: String,
    #[serde(default = "default_prefix")]
    pub subject_prefix: String,
    /// Events that trigger an email: awaiting_approval, needs_input, completed, merged, failed
    #[serde(default = "default_events")]
    pub on_events: Vec<String>,
}

fn default_vault_key() -> String {
    "smtp_app_password".into()
}
fn default_prefix() -> String {
    "[wb]".into()
}
fn default_events() -> Vec<String> {
    vec![
        "awaiting_approval".into(),
        "needs_input".into(),
        "completed".into(),
        "merged".into(),
        "failed".into(),
    ]
}

pub fn notify_config_path() -> PathBuf {
    home_dir().join(".workbench-cli").join("notify.json")
}

pub fn load_notify_config() -> Option<NotifyConfig> {
    let raw = fs::read_to_string(notify_config_path()).ok()?;
    serde_json::from_str::<NotifyConfig>(&raw).ok()
}

pub fn save_notify_config(cfg: &NotifyConfig) -> Result<PathBuf, String> {
    let path = notify_config_path();
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let body = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, body + "\n").map_err(|e| format!("write notify.json failed: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

fn load_smtp_password(cfg: &NotifyConfig) -> Result<String, String> {
    if let Ok(v) = env::var("WB_SMTP_PASSWORD") {
        let cleaned: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        if !cleaned.is_empty() {
            return Ok(cleaned);
        }
    }
    if !cfg.password_file.is_empty() {
        let raw = fs::read_to_string(&cfg.password_file)
            .map_err(|e| format!("Cannot read SMTP password file `{}`: {e}", cfg.password_file))?;
        let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        if !cleaned.is_empty() {
            return Ok(cleaned);
        }
    }
    if !cfg.vault_key.is_empty() {
        if let Some(v) = load_secret(&cfg.vault_key) {
            let cleaned: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            if !cleaned.is_empty() {
                return Ok(cleaned);
            }
        }
    }
    Err("SMTP app password not found (set --password-file, WB_SMTP_PASSWORD, or save via `wb notify setup`)".into())
}

fn read_smtp_response<R: BufRead>(reader: &mut R) -> Result<(u16, String), String> {
    let mut full = String::new();
    let mut code: u16 = 0;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("SMTP read error: {e}"))?;
        if n == 0 {
            return Err("SMTP connection closed unexpectedly".into());
        }
        full.push_str(&line);
        let bytes = line.as_bytes();
        if bytes.len() >= 3 {
            if let Ok(c) = std::str::from_utf8(&bytes[0..3]).unwrap_or("").parse::<u16>() {
                code = c;
            }
        }
        // Multiline SMTP replies have '-' at index 3; final line has ' ' or ends
        if bytes.len() < 4 || bytes[3] != b'-' {
            break;
        }
    }
    Ok((code, full.trim().to_string()))
}

fn smtp_roundtrip<S: std::io::Read + Write>(
    reader: &mut BufReader<S>,
    cmd: &str,
    expect_hundreds: u16,
) -> Result<String, String> {
    reader
        .get_mut()
        .write_all(format!("{cmd}\r\n").as_bytes())
        .map_err(|e| format!("SMTP write error: {e}"))?;
    reader
        .get_mut()
        .flush()
        .map_err(|e| format!("SMTP flush error: {e}"))?;
    let (c, r) = read_smtp_response(reader)?;
    if c / 100 != expect_hundreds {
        return Err(format!("SMTP rejected command ({c}): {r}"));
    }
    Ok(r)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_inline_html(s: &str) -> String {
    let escaped = html_escape(s);
    // Render `code` pills first, then **bold**
    let mut out = String::new();
    let mut in_code = false;
    let mut chars = escaped.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '`' {
            if in_code {
                out.push_str("</code>");
            } else {
                out.push_str("<code style=\"background:#f1f5f9;color:#0f172a;padding:1px 5px;border-radius:4px;font-family:ui-monospace,Consolas,monospace;font-size:12px;\">");
            }
            in_code = !in_code;
        } else {
            out.push(c);
        }
    }
    if in_code {
        out.push_str("</code>");
    }
    // Replace **bold** pairs cleanly
    let mut final_out = String::new();
    let mut bold_open = false;
    let parts: Vec<&str> = out.split("**").collect();
    for (idx, part) in parts.iter().enumerate() {
        final_out.push_str(part);
        if idx + 1 < parts.len() {
            if bold_open {
                final_out.push_str("</strong>");
            } else {
                final_out.push_str("<strong style=\"color:#0f172a;\">");
            }
            bold_open = !bold_open;
        }
    }
    if bold_open {
        final_out.push_str("</strong>");
    }
    final_out
}

/// Extract 4 crisp, plain TL;DR bullets from markdown agent reasoning for 3-second scanning.
pub fn extract_quick_tldr(raw_md: &str) -> Vec<String> {
    let mut bullets = Vec::new();
    for line in raw_md.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with('#')
            || t.starts_with('|')
            || t.starts_with("```")
            || t.starts_with("---")
            || t.starts_with("===")
        {
            continue;
        }
        let clean = t
            .trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' '))
            .replace("**", "")
            .replace('`', "");
        let clean = clean.trim();
        if clean.len() < 12 {
            continue;
        }
        bullets.push(clean.chars().take(155).collect());
        if bullets.len() >= 4 {
            break;
        }
    }
    bullets
}

/// Convert agent markdown (headings, bullets, numbered lists, code fences, tables) into clean scannable HTML (zero raw `#` or `**`).
pub fn markdown_to_clean_html(md: &str) -> String {
    let mut html = String::new();
    let mut in_code_block = false;
    let mut in_list = false;
    let mut in_table = false;
    let mut table_header_done = false;

    let close_containers = |h: &mut String, il: &mut bool, it: &mut bool, th: &mut bool| {
        if *il {
            h.push_str("</ul>\n");
            *il = false;
        }
        if *it {
            h.push_str("</tbody></table>\n");
            *it = false;
            *th = false;
        }
    };

    for raw_line in md.lines() {
        let t = raw_line.trim();
        if t.starts_with("```") {
            close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
            if in_code_block {
                html.push_str("</pre>\n");
                in_code_block = false;
            } else {
                html.push_str("<pre style=\"background:#0f172a;color:#e2e8f0;padding:12px 14px;border-radius:8px;overflow-x:auto;font-family:ui-monospace,Consolas,monospace;font-size:12px;line-height:1.45;\">");
                in_code_block = true;
            }
            continue;
        }
        if in_code_block {
            html.push_str(&html_escape(raw_line));
            html.push('\n');
            continue;
        }

        if t.is_empty() {
            close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
            continue;
        }

        // Markdown table
        if t.starts_with('|') && t.ends_with('|') {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            let cells: Vec<&str> = t
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            // Skip |---|---| separator row
            if cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')) {
                continue;
            }
            if !in_table {
                html.push_str("<table style=\"width:100%;border-collapse:collapse;margin:10px 0;font-size:13px;\"><thead><tr>");
                for c in &cells {
                    html.push_str(&format!(
                        "<th style=\"text-align:left;padding:7px 10px;background:#f1f5f9;border-bottom:2px solid #cbd5e1;color:#0f172a;\">{}</th>",
                        render_inline_html(c)
                    ));
                }
                html.push_str("</tr></thead><tbody>\n");
                in_table = true;
                table_header_done = true;
            } else {
                html.push_str("<tr>");
                for c in &cells {
                    html.push_str(&format!(
                        "<td style=\"padding:7px 10px;border-bottom:1px solid #e2e8f0;color:#334155;vertical-align:top;\">{}</td>",
                        render_inline_html(c)
                    ));
                }
                html.push_str("</tr>\n");
            }
            continue;
        }

        if in_table {
            html.push_str("</tbody></table>\n");
            in_table = false;
            table_header_done = false;
        }

        // Headings (#, ##, ###)
        if let Some(rest) = t.strip_prefix("### ") {
            close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
            html.push_str(&format!(
                "<h4 style=\"margin:14px 0 6px;color:#0f172a;font-size:14px;\">{}</h4>\n",
                render_inline_html(rest)
            ));
            continue;
        }
        if let Some(rest) = t.strip_prefix("## ").or_else(|| t.strip_prefix("# ")) {
            close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
            html.push_str(&format!(
                "<h3 style=\"margin:16px 0 8px;color:#0f172a;font-size:15px;border-bottom:1px solid #e2e8f0;padding-bottom:4px;\">{}</h3>\n",
                render_inline_html(rest)
            ));
            continue;
        }

        // Bullets or numbered items
        let is_bullet = t.starts_with("- ") || t.starts_with("* ") || t.starts_with("• ");
        let is_num = t.split_once(". ").map(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
        if is_bullet || is_num {
            if !in_list {
                html.push_str("<ul style=\"margin:6px 0 10px;padding-left:20px;color:#334155;\">\n");
                in_list = true;
            }
            let item_txt = if is_bullet {
                t[2..].trim()
            } else {
                t
            };
            html.push_str(&format!(
                "<li style=\"margin:4px 0;line-height:1.5;\">{}</li>\n",
                render_inline_html(item_txt)
            ));
            continue;
        }

        close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
        html.push_str(&format!(
            "<p style=\"margin:6px 0;color:#334155;line-height:1.55;\">{}</p>\n",
            render_inline_html(t)
        ));
    }

    if in_code_block {
        html.push_str("</pre>\n");
    }
    close_containers(&mut html, &mut in_list, &mut in_table, &mut table_header_done);
    html
}

/// Send an authenticated UTF-8 email (`multipart/alternative` HTML + plain fallback) over SMTPS (port 465).
pub fn send_smtp_email(cfg: &NotifyConfig, subject: &str, body_text: &str) -> Result<(), String> {
    send_smtp_multipart(cfg, subject, body_text, None)
}

pub fn send_smtp_multipart(
    cfg: &NotifyConfig,
    subject: &str,
    body_text: &str,
    body_html: Option<&str>,
) -> Result<(), String> {
    let password = load_smtp_password(cfg)?;
    let addr = format!("{}:{}", cfg.smtp_host, cfg.smtp_port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {}: {e}", cfg.smtp_host))?
        .next()
        .ok_or_else(|| format!("No socket address for {}", cfg.smtp_host))?;

    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(12))
        .map_err(|e| format!("SMTP TCP connect failed ({addr}): {e}"))?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));

    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol init failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(cfg.smtp_host.clone())
        .map_err(|_| format!("Invalid SMTP host name: {}", cfg.smtp_host))?;
    let conn = ClientConnection::new(Arc::new(tls_cfg), server_name)
        .map_err(|e| format!("TLS handshake init failed: {e}"))?;

    let tls_stream = StreamOwned::new(conn, tcp);
    let mut reader = BufReader::new(tls_stream);

    // 220 Server greeting
    let (code, greet) = read_smtp_response(&mut reader)?;
    if code != 220 {
        return Err(format!("Unexpected SMTP greeting ({code}): {greet}"));
    }

    let _ = smtp_roundtrip(&mut reader, "EHLO workbench-cli.local", 2)?;
    let _ = smtp_roundtrip(&mut reader, "AUTH LOGIN", 3)?;
    let user_b64 = base64::engine::general_purpose::STANDARD.encode(cfg.from_email.trim().as_bytes());
    let pass_b64 = base64::engine::general_purpose::STANDARD.encode(password.as_bytes());
    let _ = smtp_roundtrip(&mut reader, &user_b64, 3)?;
    let _ = smtp_roundtrip(&mut reader, &pass_b64, 2)?;
    let _ = smtp_roundtrip(&mut reader, &format!("MAIL FROM:<{}>", cfg.from_email.trim()), 2)?;
    let _ = smtp_roundtrip(&mut reader, &format!("RCPT TO:<{}>", cfg.to_email.trim()), 2)?;
    let _ = smtp_roundtrip(&mut reader, "DATA", 3)?;

    let date_hdr = Utc::now().to_rfc2822();
    let uid_hex = uuid::Uuid::new_v4().simple().to_string();
    let msg_id = format!("<wb-{uid_hex}@workbench-cli.local>");
    let clean_subject = subject.replace(['\r', '\n'], " ");

    let raw_mime = if let Some(html) = body_html {
        let boundary = format!("wb-alt-{uid_hex}");
        format!(
            "From: Workbench CLI <{}>\r\n\
             To: <{}>\r\n\
             Subject: {}\r\n\
             Date: {}\r\n\
             Message-ID: {}\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\
             \r\n\
             --{boundary}\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             \r\n\
             {}\r\n\
             --{boundary}\r\n\
             Content-Type: text/html; charset=UTF-8\r\n\
             \r\n\
             {}\r\n\
             --{boundary}--\r\n",
            cfg.from_email.trim(),
            cfg.to_email.trim(),
            clean_subject,
            date_hdr,
            msg_id,
            body_text,
            html
        )
    } else {
        format!(
            "From: Workbench CLI <{}>\r\n\
             To: <{}>\r\n\
             Subject: {}\r\n\
             Date: {}\r\n\
             Message-ID: {}\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             \r\n\
             {}\r\n",
            cfg.from_email.trim(),
            cfg.to_email.trim(),
            clean_subject,
            date_hdr,
            msg_id,
            body_text
        )
    };

    let mut payload = String::with_capacity(raw_mime.len() + 64);
    for line in raw_mime.lines() {
        let l = line.trim_end_matches('\r');
        if l.starts_with('.') {
            payload.push('.');
        }
        payload.push_str(l);
        payload.push_str("\r\n");
    }
    payload.push_str(".\r\n");

    reader
        .get_mut()
        .write_all(payload.as_bytes())
        .map_err(|e| format!("SMTP DATA write failed: {e}"))?;
    reader
        .get_mut()
        .flush()
        .map_err(|e| format!("SMTP DATA flush failed: {e}"))?;
    let (data_code, data_resp) = read_smtp_response(&mut reader)?;
    if data_code / 100 != 2 {
        return Err(format!("SMTP DATA rejected ({data_code}): {data_resp}"));
    }

    let _ = smtp_roundtrip(&mut reader, "QUIT", 2);
    Ok(())
}

/// Fire configured email trigger hook if enabled & status matches `on_events`.
pub fn maybe_send_event_email(
    run_id: &str,
    status: &str,
    repo: &str,
    harness: &str,
    task: &str,
    body_detail: &str,
) -> Option<Result<(), String>> {
    let cfg = load_notify_config()?;
    if !cfg.enabled {
        return None;
    }
    if !cfg.on_events.is_empty() && !cfg.on_events.iter().any(|e| e.eq_ignore_ascii_case(status)) {
        return None;
    }
    let (subject, plain, html) = event_mail(&cfg, run_id, status, repo, harness, task, body_detail);
    Some(send_smtp_multipart(&cfg, &subject, &plain, Some(&html)))
}

/// The subject, the text and the page of a mail about a run. A reply to it can say yes, so it
/// writes out every sign that a mail program would hide.
fn event_mail(cfg: &NotifyConfig, run_id: &str, status: &str, repo: &str, harness: &str, task: &str, body_detail: &str) -> (String, String, String) {
    let (task, body_detail) = (&*eva_approvals::visible(task), &*eva_approvals::visible(body_detail));
    let short = if run_id.len() > 4 { &run_id[run_id.len() - 4..] } else { run_id };
    let (status_label, pill_bg, pill_fg) = match status {
        "awaiting_approval" | "needs_input" => ("ACTION NEEDED", "#fef3c7", "#92400e"),
        "completed" | "merged" => ("DONE", "#dcfce7", "#166534"),
        "failed" => ("FAILED", "#fee2e2", "#991b1b"),
        other => (other, "#e2e8f0", "#1e293b"),
    };
    let short_title: String = task
        .split(']')
        .next()
        .map(|s| s.trim_start_matches('[').trim())
        .filter(|s| !s.is_empty() && s.len() <= 55)
        .unwrap_or_else(|| task)
        .chars()
        .take(55)
        .collect();
    let subject = format!(
        "{} {} ({}) - {}",
        cfg.subject_prefix, status_label, short, short_title
    );

    let tldr_bullets = extract_quick_tldr(body_detail);
    let tldr_text = if tldr_bullets.is_empty() {
        String::new()
    } else {
        format!(
            "QUICK SUMMARY:\n{}\n\n",
            tldr_bullets.iter().map(|b| format!("• {b}")).collect::<Vec<_>>().join("\n")
        )
    };
    let plain_body = format!(
        "{status_label} — {short_title} ({short})\n\
         Repo: {repo} | Harness: {harness}\n\n\
         {tldr_text}\
         REPLY TO THIS EMAIL WITH:\n\
         • approve  (or approve + short note)\n\
         • reject\n\
         • or any feedback to revise the plan\n\n\
         Terminal: wb inbox  |  wb approve {short} --bg  |  wb attach {short}\n\n\
         --- Full Details ---\n\
         {body_detail}\n"
    );

    let tldr_html = if tldr_bullets.is_empty() {
        String::new()
    } else {
        let items: String = tldr_bullets
            .iter()
            .map(|b| format!("<li style=\"margin:5px 0;font-size:14px;color:#0f172a;line-height:1.45;\">{}</li>", html_escape(b)))
            .collect();
        format!(
            "<div style=\"background:#f8fafc;border-left:4px solid #0ea5e9;padding:12px 16px;border-radius:6px;margin:14px 0;\">\
             <div style=\"font-size:11px;font-weight:700;letter-spacing:0.06em;color:#0369a1;text-transform:uppercase;margin-bottom:6px;\">Quick Summary (TL;DR)</div>\
             <ul style=\"margin:0;padding-left:18px;\">{items}</ul>\
             </div>"
        )
    };
    let rendered_details = markdown_to_clean_html(body_detail);
    let reply_box = if matches!(status, "awaiting_approval" | "needs_input") {
        format!(
            "<div style=\"background:#ecfeff;border:1px solid #a5f3fc;padding:12px 16px;border-radius:8px;margin:14px 0;font-size:13px;color:#155e75;\">\
             <strong>Quick Reply (just hit Reply on this email):</strong><br>\
             • Reply <code>approve</code> (or <code>approve + short note</code>) to execute now<br>\
             • Reply <code>reject</code> to cancel &nbsp;·&nbsp; Or reply with any feedback to revise<br>\
             <span style=\"color:#475569;font-size:12px;\">Terminal: <code>wb inbox</code> · <code>wb approve {short} --bg</code> · <code>wb attach {short}</code></span>\
             </div>"
        )
    } else {
        format!(
            "<div style=\"background:#f8fafc;border:1px solid #e2e8f0;padding:10px 14px;border-radius:8px;margin:14px 0;font-size:12px;color:#475569;\">\
             Terminal: <code>wb list</code> · <code>wb logs {short}</code>\
             </div>"
        )
    };
    let html_body = format!(
        "<!doctype html><html><body style=\"margin:0;padding:16px;background:#f1f5f9;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;color:#1e293b;\">\
         <div style=\"max-width:680px;margin:0 auto;background:#ffffff;border-radius:12px;border:1px solid #e2e8f0;padding:20px 24px;\">\
           <div style=\"margin-bottom:10px;\">\
             <span style=\"display:inline-block;background:{pill_bg};color:{pill_fg};font-weight:700;font-size:11px;padding:3px 10px;border-radius:999px;letter-spacing:0.05em;\">{status_label}</span>\
             <span style=\"font-size:12px;color:#64748b;margin-left:8px;\">{harness} · {repo} · <code>{short}</code></span>\
           </div>\
           <h2 style=\"margin:4px 0 8px;font-size:18px;color:#0f172a;line-height:1.3;\">{}</h2>\
           {tldr_html}\
           {reply_box}\
           <div style=\"margin-top:18px;padding-top:12px;border-top:1px solid #e2e8f0;font-size:13px;\">\
             <div style=\"font-size:11px;font-weight:700;letter-spacing:0.06em;color:#64748b;text-transform:uppercase;margin-bottom:8px;\">Full Plan &amp; Details</div>\
             {rendered_details}\
           </div>\
         </div>\
         </body></html>",
        html_escape(&short_title)
    );
    (subject, plain_body, html_body)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MailAction {
    Approve { extra_notes: Option<String> },
    Reject,
    Reply { feedback: String },
}

#[derive(Clone, Debug)]
pub struct InboundMailCommand {
    pub uid: String,
    pub run_id_hint: String,
    pub subject: String,
    pub action: MailAction,
}

fn processed_uids_path() -> PathBuf {
    home_dir().join(".workbench-cli").join("processed_mail_uids.json")
}

fn load_processed_uids() -> std::collections::HashSet<String> {
    fs::read_to_string(processed_uids_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn save_processed_uids(set: &std::collections::HashSet<String>) {
    let mut list: Vec<&String> = set.iter().collect();
    list.sort();
    let _ = fs::write(
        processed_uids_path(),
        serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
    );
}

pub fn extract_run_id_from_subject(subject: &str) -> Option<String> {
    // Handle RFC 2047 Q-encoded Gmail/Outlook subjects (`=28fe0d=29` -> `(fe0d)`)
    let norm = subject
        .replace("=28", "(")
        .replace("=29", ")")
        .replace("=2D", "-")
        .replace("=2d", "-")
        .replace('_', " ");
    // Match full run-... token if present
    for tok in norm.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if tok.starts_with("run-") && tok.len() >= 18 {
            return Some(tok.to_string());
        }
    }
    // Match parenthesized 4-char hex/alnum suffix like "(fe0d)" or "(7286)"
    let bytes = norm.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'(' {
            if let Some(rel_end) = norm[i + 1..].find(')') {
                let inner = norm[i + 1..i + 1 + rel_end].trim();
                if inner.len() == 4 && inner.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(inner.to_lowercase());
                }
            }
        }
    }
    None
}

pub fn clean_reply_body(raw: &str) -> String {
    // Handle simple multipart/alternative by keeping the text/plain section if boundary markers exist
    let mut text = raw.replace("=\r\n", "").replace("=\n", "");
    if let Some(plain_idx) = text.to_lowercase().find("content-type: text/plain") {
        let rest = &text[plain_idx..];
        if let Some(blank) = rest.find("\r\n\r\n").or_else(|| rest.find("\n\n")) {
            let after = &rest[blank..];
            let end = after.find("\n--").unwrap_or(after.len());
            text = after[..end].to_string();
        }
    }
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('>')
            || (t.starts_with("On ") && t.contains("wrote:"))
            || t.starts_with("From:")
            || t.starts_with("Sent:")
            || t.starts_with("-----Original Message")
            || t.starts_with("________________________________")
        {
            break;
        }
        if t.starts_with("--") && t.len() >= 2 && t.len() <= 4 {
            break;
        }
        out.push(line);
    }
    out.join("\n").trim().to_string()
}

pub fn classify_reply_action(clean_body: &str) -> Option<MailAction> {
    let trimmed = clean_body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first_line = trimmed.lines().next().unwrap_or("").trim();
    let lower = first_line.to_lowercase();
    let stripped = lower.trim_end_matches(|c: char| matches!(c, '.' | '!' | ',' | ':' | ';'));
    if matches!(stripped, "approve" | "approved" | "yes" | "y" | "go" | "go ahead" | "lgtm" | "ok") {
        let rest: String = trimmed.lines().skip(1).collect::<Vec<_>>().join("\n").trim().to_string();
        return Some(MailAction::Approve {
            extra_notes: if rest.is_empty() { None } else { Some(rest) },
        });
    }
    if stripped.starts_with("approve ") || stripped.starts_with("approved ") || stripped.starts_with("go ahead ") {
        let rest = first_line
            .split_once(' ')
            .map(|(_, r)| r.trim().to_string())
            .filter(|s| !s.is_empty());
        return Some(MailAction::Approve { extra_notes: rest });
    }
    if matches!(stripped, "reject" | "rejected" | "cancel" | "no" | "n" | "stop" | "abort") {
        return Some(MailAction::Reject);
    }
    Some(MailAction::Reply {
        feedback: trimmed.chars().take(2000).collect(),
    })
}

fn imap_cmd<S: std::io::Read + Write>(
    reader: &mut BufReader<S>,
    tag: &str,
    cmd: &str,
) -> Result<String, String> {
    reader
        .get_mut()
        .write_all(format!("{tag} {cmd}\r\n").as_bytes())
        .map_err(|e| format!("IMAP write failed: {e}"))?;
    reader
        .get_mut()
        .flush()
        .map_err(|e| format!("IMAP flush failed: {e}"))?;
    let mut out = String::new();
    let ok_prefix = format!("{tag} OK");
    let no_prefix = format!("{tag} NO");
    let bad_prefix = format!("{tag} BAD");
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("IMAP read failed: {e}"))?;
        if n == 0 {
            break;
        }
        out.push_str(&line);
        if line.starts_with(&ok_prefix) {
            return Ok(out);
        }
        if line.starts_with(&no_prefix) || line.starts_with(&bad_prefix) {
            return Err(format!("IMAP error: {}", line.trim()));
        }
    }
    Ok(out)
}

/// Poll Gmail IMAP (TLS port 993) strictly for replies FROM `cfg.to_email` matching `[wb]` run IDs.
pub fn poll_imap_replies(cfg: &NotifyConfig) -> Result<Vec<InboundMailCommand>, String> {
    let password = load_smtp_password(cfg)?;
    let imap_host = if cfg.smtp_host.starts_with("smtp.") {
        cfg.smtp_host.replacen("smtp.", "imap.", 1)
    } else {
        "imap.gmail.com".to_string()
    };
    let addr = format!("{imap_host}:993")
        .to_socket_addrs()
        .map_err(|e| format!("IMAP DNS error: {e}"))?
        .next()
        .ok_or_else(|| format!("No socket address for {imap_host}:993"))?;

    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(12))
        .map_err(|e| format!("IMAP connect failed: {e}"))?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));

    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS init failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(imap_host.clone())
        .map_err(|_| format!("Invalid IMAP host: {imap_host}"))?;
    let conn = ClientConnection::new(Arc::new(tls_cfg), server_name)
        .map_err(|e| format!("IMAP TLS handshake init failed: {e}"))?;

    let mut reader = BufReader::new(StreamOwned::new(conn, tcp));
    let mut greet = String::new();
    let _ = reader.read_line(&mut greet);

    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let _ = imap_cmd(
        &mut reader,
        "A01",
        &format!("LOGIN \"{}\" \"{}\"", esc(cfg.from_email.trim()), esc(&password)),
    )?;
    let _ = imap_cmd(&mut reader, "A02", "SELECT INBOX")?;
    let search_out = imap_cmd(
        &mut reader,
        "A03",
        &format!("UID SEARCH FROM \"{}\"", esc(cfg.to_email.trim())),
    )?;

    let mut uids: Vec<String> = Vec::new();
    for line in search_out.lines() {
        if let Some(rest) = line.strip_prefix("* SEARCH") {
            for tok in rest.split_whitespace() {
                if tok.chars().all(|c| c.is_ascii_digit()) {
                    uids.push(tok.to_string());
                }
            }
        }
    }
    // Inspect at most the 20 most recent messages from the trusted sender
    if uids.len() > 20 {
        uids = uids[uids.len() - 20..].to_vec();
    }

    let mut processed = load_processed_uids();
    let mut commands = Vec::new();
    let mut seq = 10u32;

    for uid in uids {
        if processed.contains(&uid) {
            continue;
        }
        seq += 1;
        let hdr_tag = format!("H{seq}");
        let hdr_out = imap_cmd(
            &mut reader,
            &hdr_tag,
            &format!("UID FETCH {uid} (BODY.PEEK[HEADER.FIELDS (SUBJECT FROM)])"),
        )
        .unwrap_or_default();

        // Unfold RFC 5322 multi-line headers before parsing Subject & From
        let unfolded = hdr_out.replace("\r\n ", " ").replace("\r\n\t", " ").replace("\n ", " ").replace("\n\t", " ");
        let mut subject = String::new();
        let mut from_hdr = String::new();
        for line in unfolded.lines() {
            let l = line.trim();
            let low = l.to_lowercase();
            if low.starts_with("subject:") {
                subject = l[8..].trim().to_string();
            } else if low.starts_with("from:") {
                from_hdr = l[5..].trim().to_lowercase();
            }
        }
        // Double-check strict sender allowlist & [wb] subject
        if !from_hdr.contains(&cfg.to_email.trim().to_lowercase()) {
            processed.insert(uid);
            continue;
        }
        let Some(run_hint) = extract_run_id_from_subject(&subject) else {
            processed.insert(uid);
            continue;
        };

        seq += 1;
        let body_tag = format!("B{seq}");
        let body_out = imap_cmd(
            &mut reader,
            &body_tag,
            &format!("UID FETCH {uid} (BODY.PEEK[TEXT])"),
        )
        .unwrap_or_default();

        // Strip IMAP framing lines (* N FETCH ... and trailing Bxx OK)
        let mut raw_body_lines = Vec::new();
        let mut in_body = false;
        for line in body_out.lines() {
            if !in_body {
                if line.contains("BODY[TEXT]") {
                    in_body = true;
                }
                continue;
            }
            if line.starts_with(&body_tag) || line.trim() == ")" {
                break;
            }
            raw_body_lines.push(line);
        }
        let clean = clean_reply_body(&raw_body_lines.join("\n"));
        if let Some(action) = classify_reply_action(&clean) {
            commands.push(InboundMailCommand {
                uid: uid.clone(),
                run_id_hint: run_hint,
                subject,
                action,
            });
        }
        processed.insert(uid);
    }

    let _ = imap_cmd(&mut reader, "ZZ9", "LOGOUT");
    save_processed_uids(&processed);
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notify_config_roundtrips_json() {
        let cfg = NotifyConfig {
            enabled: true,
            smtp_host: "smtp.gmail.com".into(),
            smtp_port: 465,
            from_email: "sender@example.com".into(),
            to_email: "recipient@example.com".into(),
            password_file: String::new(),
            vault_key: "smtp_app_password".into(),
            subject_prefix: "[wb]".into(),
            on_events: default_events(),
        };
        let s = serde_json::to_string(&cfg).unwrap();
        let parsed: NotifyConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed.smtp_port, 465);
        assert!(parsed.enabled);
    }

    #[test]
    fn a_mail_that_can_be_answered_with_yes_writes_out_every_sign() {
        let cfg: NotifyConfig = serde_json::from_value(serde_json::json!({
            "enabled": true, "smtp_host": "smtp.example.com", "smtp_port": 465, "from_email": "a@example.com", "to_email": "b@example.com",
        })).unwrap();
        let (subject, plain, html) = event_mail(&cfg, "run-1", "awaiting_approval", "demo-repo", "replay", "Clean\u{202e} up", "Run `rm a\u{200b}b`\rthen stop.");
        assert!(subject.ends_with("Clean<U+202E> up"), "{subject}");
        assert!(plain.contains("Run `rm a<U+200B>b`\\x0dthen stop."), "{plain}");
        assert!(html.contains("a&lt;U+200B&gt;b") && !html.contains(['\u{200b}', '\u{202e}', '\r']), "{html}");
    }

    #[test]
    fn extracts_run_id_and_classifies_email_replies() {
        assert_eq!(
            extract_run_id_from_subject("=?UTF-8?Q?Re=3A_=5Bwb=5D_ACTION_NEEDED_=28fe0d=29_Reminder?="),
            Some("fe0d".into())
        );
        assert_eq!(
            extract_run_id_from_subject("Re: [wb] ACTION NEEDED (fe0d) [billing-api] - Reminder fix"),
            Some("fe0d".into())
        );
        assert_eq!(
            classify_reply_action(&clean_reply_body("Approved.\n\nOn Mon, Nov 30 wrote:\n> old")),
            Some(MailAction::Approve { extra_notes: None })
        );
        assert_eq!(
            classify_reply_action("reject"),
            Some(MailAction::Reject)
        );
        assert_eq!(
            classify_reply_action("Use draft only and skip the alarm for now"),
            Some(MailAction::Reply { feedback: "Use draft only and skip the alarm for now".into() })
        );
        let html = markdown_to_clean_html("## Heading\n- **Bold** `code`\n| A | B |\n|---|---|\n| 1 | 2 |\n");
        assert!(html.contains("<h3") && html.contains("<strong") && html.contains("<table") && !html.contains("##"));
    }
}
