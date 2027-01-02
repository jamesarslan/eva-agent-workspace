//! Only direct messages from a trusted sender can dispatch a prepared document.
//! The model never chooses a phone number, a path or a command on this route.
use super::*;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};

const HELP: &str = "Use /pdfs for ready titles. Send a message like “Send travel guide to Family” using a listed name or number.";
const MISSING: &str = "No matching ready PDF. In Native Chat ask Eva to prepare the PDF for WhatsApp with a short title, then use /pdfs here.";
const MAX: u64 = 20 * 1024 * 1024;

fn title_ok(title: &str) -> bool {
    (1..=80).contains(&title.len())
        && title.chars().any(char::is_alphabetic)
        && title
            .chars()
            .all(|c| c.is_alphanumeric() || " _-".contains(c))
        && !title.to_lowercase().contains(" to ")
}
fn words(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn root(db: &EvaDb, session: &str) -> PathBuf {
    db.data_dir().join(format!("whatsapp-ready-{session}"))
}
pub(super) fn remove_copies(db: &EvaDb, session: &str) {
    let dir = root(db, session);
    for title in titles(&dir) {
        let _ = std::fs::remove_file(dir.join(format!("{title}.pdf")));
    }
    let _ = std::fs::remove_dir(dir);
}
fn private(folder: &std::path::Path) -> bool {
    folder
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0)
}
fn titles(folder: &std::path::Path) -> Vec<String> {
    if !private(folder) {
        return vec![];
    }
    let mut list = Vec::new();
    if let Ok(files) = std::fs::read_dir(folder) {
        for entry in files.flatten() {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".pdf"))
                .filter(|s| title_ok(s))
            else {
                continue;
            };
            let Ok(m) = path.symlink_metadata() else {
                continue;
            };
            if m.is_file() && m.nlink() == 1 && m.mode() & 0o077 == 0 && m.len() <= MAX {
                if m.modified()
                    .is_ok_and(|t| t.elapsed().is_ok_and(|age| age.as_secs() >= 7 * 86400))
                {
                    let _ = std::fs::remove_file(&path);
                } else {
                    list.push(name.to_owned());
                }
            }
        }
    }
    list.sort();
    list
}
fn recipient<'a>(cfg: &'a Config, raw: &str) -> Result<&'a Contact> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("my ").unwrap_or(raw);
    let compact: String = raw.chars().filter(|c| !" ()-".contains(*c)).collect();
    let number = compact.strip_prefix('+').unwrap_or(&compact);
    cfg.contacts.iter().find(|c| c.name.eq_ignore_ascii_case(raw) || c.number==number)
        .ok_or("That recipient is not on the list. Use a saved name or the full number with country code.")
}
fn parse(cfg: &Config, request: &str) -> Result<(String, Vec<String>)> {
    let (what, to) = request.split_once(" to ").ok_or(HELP)?;
    let what = what.trim_end_matches(".pdf");
    if !title_ok(what) {
        return Err(HELP);
    }
    let mut names = vec![];
    for part in to.trim_end_matches('.').split(" and ") {
        let c = recipient(cfg, part)?;
        if names.contains(&c.name) {
            return Err(HELP);
        }
        names.push(c.name.clone());
    }
    Ok((words(what), names))
}
/// Prepared only after reviewing one immutable file in an interactive owner chat.
pub(crate) struct Ready {
    device: Device,
    revision: String,
    folder: PathBuf,
    title: String,
    pub(crate) senders: String,
}
impl Ready {
    pub(crate) fn save(self, bytes: &[u8]) -> Result<()> {
        if bytes.len() as u64 > MAX
            || !eva_files::is_pdf(bytes)
            || crate::job_files::text_holds_secret(bytes)
        {
            return Err(INVALID);
        }
        let guard = self.device.lock();
        if !guard.as_ref().is_some_and(|d| d.revision == self.revision && d.active.is_some()) {
            return Err("The phone settings changed. Review the list again.");
        }
        if !self.folder.exists() {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&self.folder)
                .map_err(|_| NO_STORAGE)?;
        }
        if !private(&self.folder) {
            return Err(NO_STORAGE);
        }
        let list = titles(&self.folder);
        if list.len() >= 24 && !list.contains(&self.title) {
            return Err("There are already 24 ready PDFs. Remove a copy first.");
        }
        let mut file = tempfile::NamedTempFile::new_in(&self.folder).map_err(|_| NO_STORAGE)?;
        file.write_all(bytes).map_err(|_| NO_STORAGE)?;
        file.persist(self.folder.join(format!("{}.pdf", self.title)))
            .map_err(|_| NO_STORAGE)?;
        Ok(())
    }
}
impl Device {
    /// “Send me a chart to compare …” belongs to the conversation. Treat
    /// “Send … to me” as a delivery command only for an existing ready title
    /// and an authorized sender. The explicit /send command is unambiguous.
    pub(in crate::channels) fn ready_request(
        &self,
        db: &EvaDb,
        link: &Link,
        text: &str,
        current: &dyn Fn() -> bool,
    ) -> Option<Result<String>> {
        let lower = text.to_lowercase();
        if lower.starts_with("send me ") {
            return None;
        }
        if let Some(title) = lower
            .strip_prefix("send ")
            .and_then(|s| s.trim_end_matches('.').strip_suffix(" to me"))
        {
            let session = self
                .lock()
                .as_ref()
                .filter(|d| {
                    current() && d.active.as_ref().is_some_and(|b| b.authorized(link))
                        && d.config
                            .contacts
                            .iter()
                            .any(|c| c.can_send && c.number == link.peer)
                })
                .map(|d| d.config.session.clone())?;
            if !titles(&root(db, &session)).contains(&words(title.trim_end_matches(".pdf"))) {
                return None;
            }
        }
        Some(self.command(db, link, text, current))
    }

    pub(crate) fn prepare(&self, db: &EvaDb, title: &str) -> Result<Ready> {
        if !title_ok(title)
            || !title_ok(&words(title))
            || !crate::evidence_gate::scan_deterministic_secrets(title).is_empty()
        {
            return Err("Use a short PDF title with letters, numbers, spaces, underscores or dashes. Leave out the extension and the word ‘to’.");
        }
        let guard = self.lock();
        let d = guard
            .as_ref()
            .filter(|d| d.active.is_some())
            .ok_or(OFFLINE)?;
        let senders = d
            .config
            .contacts
            .iter()
            .filter(|c| c.can_send)
            .map(|c| format!("{} (…{})", c.name, &c.number[c.number.len() - 4..]))
            .collect::<Vec<_>>();
        if senders.is_empty() {
            return Err("Enable sending ready PDFs for a trusted person in Settings → Messaging → Edit people first.");
        }
        Ok(Ready {
            device: self.clone(),
            revision: d.revision.clone(),
            folder: root(db, &d.config.session),
            title: words(title),
            senders: senders.join(", "),
        })
    }

    fn command(
        &self,
        db: &EvaDb,
        link: &Link,
        text: &str,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        let (cfg, revision) = {
            let guard = self.lock();
            let d = guard
                .as_ref()
                .filter(|d| current() && d.active.as_ref().is_some_and(|b| b.authorized(link)))
                .ok_or(OFFLINE)?;
            if !d
                .config
                .contacts
                .iter()
                .any(|c| c.can_send && c.number == link.peer)
            {
                return Err("This number can chat but cannot send ready PDFs. The owner can change that in Settings → Messaging → Edit people.");
            }
            (d.config.clone(), d.revision.clone())
        };
        let folder = root(db, &cfg.session);
        let all = titles(&folder);
        if text == "/pdfs" {
            if all.is_empty() {
                return Err(MISSING);
            }
            return Ok(format!("Ready PDFs\n{}\n\n{HELP}", all.join("\n")));
        }
        let lower = text.to_lowercase();
        let request = lower
            .strip_prefix("send ")
            .or_else(|| lower.strip_prefix("/send "))
            .ok_or(HELP)?;
        let (what, names) = parse(&cfg, request)?;
        let mut found = all.iter().filter(|s| words(s) == what);
        let title = found.next().ok_or(MISSING)?;
        if found.next().is_some() {
            return Err(HELP);
        }
        let name = format!("{title}.pdf");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(folder.join(&name))
            .map_err(|_| MISSING)?;
        let meta = file.metadata().map_err(|_| MISSING)?;
        if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(MISSING);
        }
        let mut bytes = Vec::new();
        file.take(MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| MISSING)?;
        if bytes.len() as u64 > MAX
            || !eva_files::is_pdf(&bytes)
            || crate::job_files::text_holds_secret(&bytes)
        {
            return Err(MISSING);
        }
        let delivery = self.select(&names)?;
        if delivery.revision != revision {
            return Err("The people changed. Nothing was sent.");
        }
        let result = delivery.send(&name, &bytes, None, current);
        db.append_audit(
            &link.id,
            if result.is_ok() {
                "whatsapp_pdf_accepted"
            } else {
                "whatsapp_pdf_unconfirmed"
            },
            &format!("{:x}", Sha256::digest(&bytes)),
        );
        Ok(format!("WhatsApp accepted {name} for {}.", result?))
    }
}
